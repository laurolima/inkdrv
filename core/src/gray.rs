//! Gray8: eight tones, driven by whole-frame pushes chosen from the panel
//! measurements of Phase 5 (docs/phase5, `gray_data.rs`).
//!
//! A settled gray is a state (tone, approach): the approach is the direction
//! of the push that made it, because the panel's restart dead time depends on
//! it. Rows: `0x200 | tone << 6 | toward_black << 5 | frames`; the push runs
//! `frames` frames toward its tone's level, and once parked the same row
//! records the state (frames 0: settled without a push, e.g. on import).
//! A settled pixel is planned from the measured table; a pixel mid-push (a
//! retarget) or one the stock driver left at an arbitrary gray is planned
//! from the response model: rail curves plus the dead time from rest.
//! Levels are 0 (white) ..= 255 (black).

use crate::gray_data::{DEAD_TIME, FRAMES, FULL, TOWARD_BLACK, TOWARD_WHITE};
use crate::seq::{Curve, Library, MAX_PUSH, Plan, STEPS};
use crate::wb::Row;
use crate::wfm::Code;

pub const TONES: u8 = 8;
const ROWS: u16 = 0x200;
const STOCK_ROWS: u16 = 0x0C0;
const LEN_BITS: u16 = 0x1F;

/// All-zero bytes are valid; `init` fills it in place (kernel stack budget).
#[derive(Clone, Copy)]
pub struct Gray8 {
    /// [toward white, toward black]: progress toward that rail.
    curves: [Curve; 2],
    /// Per source gray: base tone << 9 | the threshold below which it rounds
    /// up (0 never, 256 always); `tone` is one lookup and one compare.
    quant: [u16; 256],
}

impl Gray8 {
    pub const WHITE: u8 = 0;
    pub const BLACK: u8 = TONES - 1;
    /// What `tone_of` says for a stock gray no tone matches: equal to no target.
    pub const STOCK_GRAY: u8 = TONES;

    pub fn init(&mut self) {
        let [w, b] = &mut self.curves;
        w.init(&TOWARD_WHITE);
        b.init(&TOWARD_BLACK);
        for (gray, q) in self.quant.iter_mut().enumerate() {
            let y = (255 - gray as u32) * u32::from(Self::BLACK);    // tone t sits at 255 t
            let (base, frac) = (y / 255, (y % 255) * 256 / 255);
            // Within ~1.6% of a tone (8-level content rounds them: 36, 73, 109, ...)
            // it is that tone exactly, so flat grays don't speckle.
            let up_below = match frac {
                0..=4 => 0,
                251.. => 256,
                f => f,
            };
            *q = (base << 9 | up_below) as u16;
        }
    }

    /// Nominal level of a tone.
    pub fn level(tone: u8) -> u8 {
        (u32::from(tone.min(Self::BLACK)) * 255 / u32::from(Self::BLACK)) as u8
    }

    /// A push of `frames` toward `tone`, coming from direction `black` (true: toward black).
    pub fn push(tone: u8, black: bool, frames: u8) -> Row {
        let r = ROWS | u16::from(tone.min(Self::BLACK)) << 6 | u16::from(black) << 5 | u16::from(frames.min(MAX_PUSH as u8));
        Row::new(r).unwrap_or(Row::HOLD)
    }

    fn is_gray(row: Row) -> bool {
        row.get() & ROWS != 0
    }

    fn is_stock(row: Row) -> bool {
        row.get() & 0x3F0 == STOCK_ROWS
    }

    fn toward_black(row: Row) -> bool {
        row.get() & 0x20 != 0
    }

    /// Frames a row drives (at most MAX_PUSH: the LUT's last frame holds).
    fn frames_of(row: Row) -> u8 {
        if Self::is_gray(row) { ((row.get() & LEN_BITS) as u8).min(MAX_PUSH as u8) } else { 0 }
    }

    fn longest() -> u8 {
        Self::full(true).max(Self::full(false))
    }

    /// How far `level` is toward black (`black`) or white.
    fn progress_to(black: bool, level: u8) -> u8 {
        if black { level } else { 255 - level }
    }

    fn level_from(black: bool, progress: u8) -> u8 {
        if black { progress } else { 255 - progress }
    }

    fn curve(&self, black: bool) -> &Curve {
        let [w, b] = &self.curves;
        if black { b } else { w }
    }

    /// Dead time (1/8 frames) of a push toward `black` from a pixel at rest
    /// whose last push was toward `approach` (None: unknown, the mean).
    fn dead_time(approach: Option<bool>, black: bool) -> u32 {
        let d = usize::from(black);
        let row = |a: usize| DEAD_TIME.get(a).and_then(|r| r.get(d)).copied().unwrap_or(0);
        match approach {
            Some(a) => row(usize::from(a)),
            None => (row(0) + row(1)) / 2,
        }
    }

    /// Frames from `level` to `want`'s level by the model (`dead` in 1/8 frames).
    fn frames_by_model(&self, level: u8, want: u8, dead: u32) -> u8 {
        let black = Self::level(want) > level;
        let c = self.curve(black);
        let from = c.pos(Self::progress_to(black, level));
        let to = c.pos(Self::progress_to(black, Self::level(want)));
        if to <= from {
            return 0;                           // already there: the dead time alone moves nothing
        }
        let n = (to - from + dead + STEPS / 2) / STEPS;
        n.min(u32::from(Self::longest())) as u8
    }

    fn full(black: bool) -> u8 {
        FULL.get(usize::from(black)).copied().unwrap_or(28)
    }
}

impl Library for Gray8 {
    /// Room for the longest push (a full one plus DC payback); the last frame holds.
    fn frames(&self) -> usize {
        MAX_PUSH + 1
    }

    /// Gray 0 (black) ..= 255 (white) to tones 7 ..= 0, dithered between the two
    /// nearest tones by the pixel's blue-noise threshold (table from `init`).
    fn tone(&self, gray: u8, threshold: u8) -> u8 {
        let q = self.quant.get(usize::from(gray)).copied().unwrap_or(0);
        let up = u16::from(threshold) < q & 0x1FF;
        ((q >> 9) + u16::from(up)).min(u16::from(Self::BLACK)) as u8
    }

    fn row_to(&self, tone: u8) -> Row {
        Self::push(tone, tone != Self::WHITE, 0)
    }

    fn tone_of(&self, row: Row) -> u8 {
        if Self::is_gray(row) {
            (row.get() >> 6 & 7) as u8
        } else if Self::is_stock(row) {
            Self::STOCK_GRAY
        } else {
            Self::WHITE
        }
    }

    fn shows(&self, row: Row) -> u8 {
        if Self::is_stock(row) {
            ((15 - (row.get() & 0xF)) * 17) as u8
        } else {
            Self::level(self.tone_of(row))
        }
    }

    /// The rail curve from the level's position, after the restart dead time
    /// of a gray at rest (a rail's own curve already starts from rest). The
    /// approach that made the gray isn't recorded mid-push: the mean of the two.
    fn after(&self, level: u8, row: Row, k: u32) -> u8 {
        let n = u32::from(Self::frames_of(row)).min(k);
        if n == 0 {
            return level;
        }
        let black = Self::toward_black(row);
        let c = self.curve(black);
        let dead = if level == 0 || level == 255 { 0 } else { Self::dead_time(None, black) };
        let moved = (n * STEPS).saturating_sub(dead);
        Self::level_from(black, c.progress(c.pos(Self::progress_to(black, level)) + moved))
    }

    fn plan(&self, row: Row, moving: bool, level: u8, want: u8) -> Plan {
        let want = want.min(Self::BLACK);
        let tone = self.tone_of(row);
        let black = if moving && Self::level(want) == level {
            Self::toward_black(row)             // already there: keep the approach it came by
        } else if moving || Self::is_stock(row) || tone == Self::STOCK_GRAY {
            Self::level(want) > level
        } else {
            want > tone
        };
        if want == Self::WHITE || want == Self::BLACK {
            return Plan::Drive(Self::push(want, black, Self::full(black)));   // rails: full, saturating
        }
        // Off the table (a retarget mid-push, or a stock gray): the model, with
        // the same mean dead time `after` assumes, so plan and estimate agree.
        // A reversal mid-push likely costs a restart too; a rail's curve has its own.
        let frames = if moving || Self::is_stock(row) || tone == Self::STOCK_GRAY {
            let dead = if level == 0 || level == 255 { 0 } else { Self::dead_time(None, black) };
            self.frames_by_model(level, want, dead)
        } else {
            let approach = usize::from(Self::toward_black(row) || tone == Self::BLACK);
            FRAMES.get(usize::from(tone)).and_then(|a| a.get(approach)).and_then(|u| u.get(usize::from(want))).copied().unwrap_or(0)
        };
        if frames == 0 {
            Plan::Park(Self::push(want, black, 0))
        } else {
            Plan::Drive(Self::push(want, black, frames))
        }
    }

    fn drive(&self, row: Row) -> i32 {
        let n = i32::from(Self::frames_of(row));
        if Self::toward_black(row) { n } else { -n }
    }

    /// Only pushes to a rail are lengthened: a gray target needs its exact frames.
    fn balance(&self, row: Row, dc: i32) -> Row {
        let (t, n, black) = (self.tone_of(row), i32::from(Self::frames_of(row)), Self::toward_black(row));
        if n == 0 || !Self::is_gray(row) {
            return row;
        }
        match t {
            Self::WHITE if dc > 0 && !black => Self::push(t, false, (n + dc).min(MAX_PUSH as i32) as u8),
            Self::BLACK if dc < 0 && black => Self::push(t, true, (n - dc).min(MAX_PUSH as i32) as u8),
            _ => row,
        }
    }

    fn code(&self, row: Row, frame: usize) -> Code {
        if !Self::is_gray(row) || frame >= usize::from(Self::frames_of(row)) {
            Code::Hold
        } else if Self::toward_black(row) {
            Code::Black
        } else {
            Code::White
        }
    }

    /// A stock gray exactly on a tone's export value settles on that tone;
    /// any other stays a stock gray (planned by the model from its level).
    fn settled_row(&self, y4: u8) -> Row {
        let y4 = y4.min(15);
        match (0..TONES).find(|&t| self.row_y4(self.row_to(t)) == y4) {
            Some(t) => self.row_to(t),
            None => Row::new(STOCK_ROWS | u16::from(y4)).unwrap_or(Row::HOLD),
        }
    }

    fn row_y4(&self, row: Row) -> u8 {
        if Self::is_stock(row) {
            (row.get() & 0xF) as u8
        } else {
            let t = u32::from(self.tone_of(row));
            (15 - (t * 15 + u32::from(Self::BLACK) / 2) / u32::from(Self::BLACK)) as u8
        }
    }

    /// A gray approached from black hands back CP = NP ^ 1: the approach (and
    /// with it the next push's dead time and table column) survives an idle
    /// hand-back. Rails and stock grays: CP = NP.
    fn row_cp(&self, row: Row) -> u8 {
        let y4 = self.row_y4(row);
        let t = self.tone_of(row);
        if Self::is_gray(row) && t != Self::WHITE && t != Self::BLACK && Self::toward_black(row) { y4 ^ 1 } else { y4 }
    }

    fn row_from_stock(&self, np: u8, cp: u8) -> Row {
        let row = self.settled_row(np);
        let t = self.tone_of(row);
        if Self::is_gray(row) && t != Self::WHITE && t != Self::BLACK {
            Self::push(t, cp != np, 0)
        } else {
            row
        }
    }
}

#[cfg(test)]
pub fn gray8() -> Box<Gray8> {
    // SAFETY: all-zero bytes are a valid Gray8 (plain integer arrays).
    let mut g: Box<Gray8> = unsafe { Box::new_zeroed().assume_init() };
    g.init();
    g
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_round_trip_and_drive() {
        let g = gray8();
        for t in 0..TONES {
            assert_eq!(g.tone_of(g.row_to(t)), t);
            assert_eq!(g.code(g.row_to(t), 0), Code::Hold, "a settled row never drives");
            for black in [false, true] {
                let r = Gray8::push(t, black, 5);
                assert_eq!(g.tone_of(r), t);
                assert_eq!(g.code(r, 4), if black { Code::Black } else { Code::White });
                assert_eq!(g.code(r, 5), Code::Hold);
            }
        }
        assert_eq!(g.frames(), 32);
    }

    #[test]
    fn tones_quantize_and_dither() {
        let g = gray8();
        assert_eq!((g.tone(255, 0), g.tone(255, 255), g.tone(0, 0), g.tone(0, 255)), (0, 0, 7, 7));
        // Midway between tones 3 and 4: the threshold decides, about half each.
        let mid = 255 - (3 * 255 / 7 + 255 / 14) as u8;
        let fours = (0..=255u8).filter(|&t| g.tone(mid, t) == 4).count();
        assert!((100..160).contains(&fours), "{fours}");
        assert!((0..=255u8).all(|t| (3..=4).contains(&g.tone(mid, t))));
        // KOReader's rounded 8-level grays map to one tone, no speckle.
        for (t, v) in [0u8, 36, 73, 109, 146, 182, 219, 255].iter().enumerate() {
            assert!((0..=255u8).all(|thr| g.tone(255 - v, thr) == t as u8), "tone {t}");
        }
    }

    #[test]
    fn settled_pixels_use_the_measured_table() {
        let g = gray8();
        // Tone 3 approached from black (row toward black) to 5: the table's 5 frames, toward black.
        let from = Gray8::push(3, true, 4);
        assert_eq!(g.plan(from, false, Gray8::level(3), 5), Plan::Drive(Gray8::push(5, true, 5)));
        // ... approached from white to 1: 4 frames toward white.
        let from = Gray8::push(3, false, 2);
        assert_eq!(g.plan(from, false, Gray8::level(3), 1), Plan::Drive(Gray8::push(1, false, 4)));
        // Rails always get full pushes.
        assert_eq!(g.plan(from, false, Gray8::level(3), 7), Plan::Drive(Gray8::push(7, true, 28)));
        assert_eq!(g.plan(from, false, Gray8::level(3), 0), Plan::Drive(Gray8::push(0, false, 24)));
    }

    #[test]
    fn retargets_and_stock_grays_use_the_model() {
        let g = gray8();
        // A pixel moving toward black, already at tone 4's level, retargeted to 4: park.
        let moving = Gray8::push(6, true, 9);
        assert_eq!(g.plan(moving, true, Gray8::level(4), 4), Plan::Park(Gray8::push(4, true, 0)));
        // From a stock gray a bit below tone 4, toward 4: a short push toward black.
        let stock = g.settled_row(8);
        assert_eq!(g.tone_of(stock), Gray8::STOCK_GRAY);
        match g.plan(stock, false, g.shows(stock), 4) {
            Plan::Drive(r) => assert!(Gray8::toward_black(r) && (1..=3).contains(&Gray8::frames_of(r)), "{r:?}"),
            p => panic!("{p:?}"),
        }
        // The model and the table agree to a frame or so on a typical transition.
        let model = g.frames_by_model(Gray8::level(1), 4, Gray8::dead_time(Some(true), true));
        assert!((4..=6).contains(&model), "{model}");
    }

    #[test]
    fn stock_round_trip() {
        let g = gray8();
        for t in 0..TONES {
            assert_eq!(g.tone_of(g.settled_row(g.row_y4(g.row_to(t)))), t);
        }
        assert_eq!(g.row_y4(g.row_to(0)), 15);
        assert_eq!(g.row_y4(g.row_to(7)), 0);
        assert_eq!(g.shows(g.settled_row(7)), 136);
        // The approach rides on CP across a hand-back.
        for t in 1..Gray8::BLACK {
            for black in [false, true] {
                let r = Gray8::push(t, black, 3);
                let back = g.row_from_stock(g.row_y4(r), g.row_cp(r));
                assert_eq!((g.tone_of(back), Gray8::toward_black(back)), (t, black));
            }
        }
    }

    #[test]
    fn after_holds_through_the_dead_time() {
        let g = gray8();
        let r = Gray8::push(7, true, 10);
        assert_eq!(g.after(0, r, 1), 0, "within the dead time from rest");
        assert!(g.after(0, r, 6) > 60);
        assert!(g.after(0, r, 10) <= g.after(0, r, 20), "stops after its frames");
    }
}
