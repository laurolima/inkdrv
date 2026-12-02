//! Sequence libraries: which waveform row drives a pixel where, and a model
//! of where the ink is part-way through a push.
//!
//! A pixel's WB entry names a row. While its LUT runs, the row is a push of
//! `n` frames toward a tone; once parked, the same row records the tone the
//! pixel settled at. Levels are 0 (white) ..= 255 (black).

use crate::wb::Row;
use crate::wfm::Code;

/// What to do with a pixel whose target changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Plan {
    /// Nothing to drive: park it on this row (it already shows the target).
    Park(Row),
    /// Start this row on the new LUT.
    Drive(Row),
}

pub trait Library {
    /// Frames per LUT run (the last one holds).
    fn frames(&self) -> usize;
    /// The tone a source gray value maps to, given its pixel's mask threshold.
    fn tone(&self, gray: u8, threshold: u8) -> u8;
    /// The parked row of a pixel settled at `tone` (taking over from a shadow).
    fn row_to(&self, tone: u8) -> Row;
    /// The tone a row drives to (or records).
    fn tone_of(&self, row: Row) -> u8;
    /// Level a pixel parked on `row` shows; for a push row, the level its target shows.
    fn shows(&self, row: Row) -> u8;
    /// Level after `k` frames of `row`, started at `level`.
    fn after(&self, level: u8, row: Row, k: u32) -> u8;
    /// How to take a pixel on `row` to tone `want`: parked (`moving` false), or
    /// mid-push and estimated at `level`.
    fn plan(&self, row: Row, moving: bool, level: u8, want: u8) -> Plan;
    /// One waveform entry.
    fn code(&self, row: Row, frame: usize) -> Code;
    /// Signed frames `row` drives: + toward black, - toward white (the DC it adds).
    fn drive(&self, row: Row) -> i32;
    /// `row`, lengthened to pay back the pixel's accumulated DC (`dc` frames,
    /// positive when black-heavy) where extra frames change nothing visible:
    /// a push to a rail, in the direction it already drives. Default: unchanged.
    fn balance(&self, row: Row, dc: i32) -> Row {
        let _ = dc;
        row
    }
    /// The parked row for a pixel the stock driver left at 4-bit gray `y4`
    /// (0 black ..= 15 white): a tone's row, or one recording a level that is
    /// no tone (it matches no target, so new content always drives it).
    fn settled_row(&self, y4: u8) -> Row;
    /// The stock 4-bit gray a parked row shows.
    fn row_y4(&self, row: Row) -> u8;
    /// The CP nibble exported beside `row_y4`. The stock driver overwrites CP
    /// with NP before it uses either, so for an idle pixel CP is free to carry
    /// a library's own state across a hand-back. Default: equal (settled).
    fn row_cp(&self, row: Row) -> u8 {
        self.row_y4(row)
    }
    /// The parked row for a stock entry's (NP, CP). Default: NP only.
    fn row_from_stock(&self, np: u8, cp: u8) -> Row {
        let _ = cp;
        self.settled_row(np)
    }
}

/// Longest push, in frames (rows hold 5 bits of length).
pub const MAX_PUSH: usize = 31;
/// Frames the ladders measured; past them a curve stays at 255.
pub const MEASURED: usize = 20;
/// Curve positions per frame.
pub(crate) const STEPS: u32 = 8;
const END: u32 = STEPS * MAX_PUSH as u32;

/// Measured response at 136 Hz: how far a pixel has moved, 0..=255, after k
/// frames of push from a settled rail. Ladders of 2026-12-01 (two runs each,
/// docs/phase3/): >90% of the change happens in the first 10 frames; the rest
/// creeps in slowly, reaching GC16 white (~94% of GC16 black) after 17-18
/// frames. A pixel driven to the other rail just before needs more: pushes of
/// 28 frames to black and 24 to white (the defaults) leave trails at the
/// camera's noise floor; 17 and 18 leave ~6% and ~3%.
/// Strictly increasing below 255: the level alone is the state, and a flat
/// step would hold a pixel stepped frame by frame (the sim does) forever.
pub const BLACKEN_136: [u8; MEASURED + 1] =
    [0, 4, 20, 51, 88, 124, 162, 188, 211, 218, 232, 241, 246, 248, 249, 251, 253, 255, 255, 255, 255];
pub const WHITEN_136: [u8; MEASURED + 1] =
    [0, 5, 23, 54, 91, 138, 171, 197, 209, 225, 234, 238, 240, 243, 249, 251, 252, 254, 255, 255, 255];

/// Progress along one push curve, in 1/STEPS frame steps (0..=END).
#[derive(Clone, Copy)]
pub struct Curve {
    /// Position at which a pixel with this much progress sits.
    pos: [u8; 256],
    /// Progress at each position.
    progress: [u8; 256],
}

impl Curve {
    /// Fills the tables from `pts` (progress after 0, 1, .. frames, monotone;
    /// 255 past the end).
    pub fn init(&mut self, pts: &[u8]) {
        for (p, out) in self.progress.iter_mut().enumerate() {
            let (k, f) = (p / STEPS as usize, p as u32 % STEPS);
            let a = u32::from(pts.get(k).copied().unwrap_or(255));
            let b = u32::from(pts.get(k + 1).copied().unwrap_or(255));
            *out = ((a * (STEPS - f) + b * f) / STEPS) as u8;
        }
        // The first position whose progress reaches v.
        let mut p = 0usize;
        for (v, out) in self.pos.iter_mut().enumerate() {
            while p < END as usize && self.progress.get(p).is_some_and(|&n| usize::from(n) < v) {
                p += 1;
            }
            *out = p as u8;
        }
    }

    pub(crate) fn pos(&self, progress: u8) -> u32 {
        u32::from(self.pos.get(usize::from(progress)).copied().unwrap_or(END as u8))
    }

    pub(crate) fn progress(&self, pos: u32) -> u8 {
        self.progress.get(pos.min(255) as usize).copied().unwrap_or(255)
    }
}

/// Black and white: pushes of 1..=full frames toward either rail, with the
/// 136 Hz response model; gray input is thresholded by the blue-noise mask.
/// All-zero bytes are valid; `init` fills it in place (kernel stack budget).
#[derive(Clone, Copy)]
pub struct Bw {
    full: [u8; 2],
    curves: [Curve; 2],
}

/// Rows: tone in bits 9..5, push length (1..=MAX_PUSH frames) in bits 4..0.
/// STOCK_ROWS only park: a gray the stock driver left (4-bit value in bits 3..0).
const BLACK_ROWS: u16 = 0x040;
const WHITE_ROWS: u16 = 0x080;
const STOCK_ROWS: u16 = 0x0C0;
const TONE_BITS: u16 = 0x3E0;
const LEN_BITS: u16 = 0x01F;

impl Bw {
    pub const WHITE: u8 = 0;
    pub const BLACK: u8 = 1;
    /// What `tone_of` says for a stock gray: equal to no target.
    pub const STOCK_GRAY: u8 = 2;

    /// Full pushes of `black` and `white` frames (136 Hz defaults 28 and 24;
    /// the curves reach 255 at 17 and 18, the rest is margin for charge).
    pub fn init(&mut self, black: u8, white: u8) {
        self.full = [white, black].map(|n| n.clamp(1, MAX_PUSH as u8));
        let [w, b] = &mut self.curves;
        w.init(&WHITEN_136);
        b.init(&BLACKEN_136);
    }

    fn curve(&self, tone: u8) -> &Curve {
        let [white, black] = &self.curves;
        if tone == Self::BLACK { black } else { white }
    }

    fn full(&self, tone: u8) -> u8 {
        let [white, black] = self.full;
        if tone == Self::BLACK { black } else { white }
    }

    /// How far `level` already is toward `tone`.
    fn progress_to(tone: u8, level: u8) -> u8 {
        if tone == Self::BLACK { level } else { 255 - level }
    }

    fn level_from(tone: u8, progress: u8) -> u8 {
        if tone == Self::BLACK { progress } else { 255 - progress }
    }

    fn push_len(row: Row) -> u8 {
        (row.get() & LEN_BITS) as u8
    }

    /// A push of `n` frames toward `tone`.
    pub fn push(&self, tone: u8, n: u8) -> Row {
        let base = if tone == Self::BLACK { BLACK_ROWS } else { WHITE_ROWS };
        Row::new(base | u16::from(n.clamp(1, MAX_PUSH as u8))).unwrap_or(Row::HOLD)
    }

    /// Level of a settled pixel showing `tone`.
    pub fn rail(&self, tone: u8) -> u8 {
        match tone {
            Self::BLACK => 255,
            Self::STOCK_GRAY => 128,  // a start-level guess for a retarget; parked ones get full pushes
            _ => 0,
        }
    }

    /// Frames of push that take `level` to `tone` (0: already there).
    pub fn needed(&self, level: u8, tone: u8) -> u8 {
        let progress = Self::progress_to(tone, level);
        if progress == 255 {
            return 0; // already at the rail: never drive a pixel that shows its target
        }
        let full = u32::from(self.full(tone)) * STEPS;
        (full.saturating_sub(self.curve(tone).pos(progress)).div_ceil(STEPS)) as u8
    }
}

impl Library for Bw {
    /// Room for the longest push (a full one plus DC payback); the last frame holds.
    fn frames(&self) -> usize {
        MAX_PUSH + 1
    }

    fn tone(&self, gray: u8, threshold: u8) -> u8 {
        if gray < threshold { Self::BLACK } else { Self::WHITE }
    }

    fn row_to(&self, tone: u8) -> Row {
        self.push(tone, self.full(tone))
    }

    fn tone_of(&self, row: Row) -> u8 {
        match row.get() & TONE_BITS {
            BLACK_ROWS => Self::BLACK,
            STOCK_ROWS => Self::STOCK_GRAY,
            _ => Self::WHITE,
        }
    }

    fn after(&self, level: u8, row: Row, k: u32) -> u8 {
        let tone = self.tone_of(row);
        let c = self.curve(tone);
        let pos = c.pos(Self::progress_to(tone, level)) + STEPS * k.min(u32::from(Self::push_len(row)));
        Self::level_from(tone, c.progress(pos))
    }

    fn shows(&self, row: Row) -> u8 {
        self.rail(self.tone_of(row))
    }

    /// A settled pixel flipping tone takes the full push; one mid-push gets
    /// exactly the push from its estimated level (none if it is there).
    fn plan(&self, _row: Row, moving: bool, level: u8, want: u8) -> Plan {
        match (moving, self.needed(level, want)) {
            (false, _) => Plan::Drive(self.row_to(want)),
            (true, 0) => Plan::Park(self.row_to(want)),
            (true, k) => Plan::Drive(self.push(want, k)),
        }
    }

    fn code(&self, row: Row, frame: usize) -> Code {
        // Rows hold at most MAX_PUSH frames, so every row ends holding.
        match (row.get() & TONE_BITS, frame < usize::from(Self::push_len(row))) {
            (BLACK_ROWS, true) => Code::Black,
            (WHITE_ROWS, true) => Code::White,
            _ => Code::Hold,
        }
    }

    fn drive(&self, row: Row) -> i32 {
        let n = i32::from(Self::push_len(row));
        match row.get() & TONE_BITS {
            BLACK_ROWS => n,
            WHITE_ROWS => -n,
            _ => 0,
        }
    }

    /// Every bw push ends on a rail: a white push pays back black-heavy DC with
    /// extra white frames, a black push white-heavy DC with extra black ones.
    fn balance(&self, row: Row, dc: i32) -> Row {
        let n = i32::from(Self::push_len(row));
        match self.tone_of(row) {
            Self::WHITE if dc > 0 && row.get() & TONE_BITS == WHITE_ROWS => self.push(Self::WHITE, (n + dc).min(MAX_PUSH as i32) as u8),
            Self::BLACK if dc < 0 => self.push(Self::BLACK, (n - dc).min(MAX_PUSH as i32) as u8),
            _ => row,
        }
    }

    fn settled_row(&self, y4: u8) -> Row {
        match y4 {
            0 => self.row_to(Self::BLACK),
            15.. => self.row_to(Self::WHITE),
            g => Row::new(STOCK_ROWS | u16::from(g)).unwrap_or(Row::HOLD),
        }
    }

    fn row_y4(&self, row: Row) -> u8 {
        match self.tone_of(row) {
            Self::BLACK => 0,
            Self::STOCK_GRAY => (row.get() & 0xF) as u8,
            _ => 15,
        }
    }
}

#[cfg(test)]
pub fn bw() -> Box<Bw> {
    // SAFETY: all-zero bytes are a valid Bw (plain integer arrays).
    let mut b: Box<Bw> = unsafe { Box::new_zeroed().assume_init() };
    b.init(28, 24);
    b
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_round_trip() {
        let lib = bw();
        for t in [Bw::WHITE, Bw::BLACK] {
            assert_eq!(lib.tone_of(lib.row_to(t)), t);
            assert_eq!(lib.tone_of(lib.push(t, 3)), t);
        }
        assert_eq!(lib.code(lib.row_to(Bw::BLACK), 27), Code::Black);
        assert_eq!(lib.code(lib.row_to(Bw::BLACK), 28), Code::Hold);
        assert_eq!(lib.code(lib.row_to(Bw::WHITE), 23), Code::White);
        assert_eq!(lib.code(lib.row_to(Bw::WHITE), 24), Code::Hold);
        assert_eq!(lib.code(Row::HOLD, 0), Code::Hold);
        assert_eq!(lib.frames(), 32);
        for t in [Bw::WHITE, Bw::BLACK] {
            let long = lib.push(t, MAX_PUSH as u8);
            assert_eq!((lib.tone_of(long), Bw::push_len(long)), (t, MAX_PUSH as u8));
        }
    }

    #[test]
    fn curves_rise_strictly_until_full() {
        for t in [&BLACKEN_136, &WHITEN_136] {
            for w in t.windows(2) {
                let [a, b] = [w.first().copied(), w.get(1).copied()].map(|v| v.unwrap_or(255));
                assert!(a < b || a == 255, "{t:?}: flat or falling step at {a}");
            }
        }
    }

    #[test]
    fn most_of_a_push_happens_early() {
        let lib = bw();
        for t in [Bw::WHITE, Bw::BLACK] {
            let start = lib.rail(t ^ 1);
            let moved = lib.after(start, lib.row_to(t), 10).abs_diff(start);
            assert!(moved >= 230, "tone {t}: {moved}/255 after 10 frames");
        }
    }

    #[test]
    fn model_follows_the_ladder() {
        let lib = bw();
        let black = lib.row_to(Bw::BLACK);
        for (k, &v) in BLACKEN_136.iter().enumerate().take(18) {
            assert_eq!(lib.after(0, black, k as u32), v, "{k} frames from white");
        }
        assert_eq!(lib.needed(0, Bw::BLACK), 28);
        assert_eq!(lib.needed(255, Bw::BLACK), 0, "already black");
        assert_eq!(lib.needed(250, Bw::BLACK), 14, "the slow tail, then the charge margin");
        assert_eq!(lib.needed(0, Bw::WHITE), 0, "already white");
        assert_eq!(lib.needed(255, Bw::WHITE), 24, "a full white push");
        // Halfway down, a reversal needs fewer frames than a full push.
        let mid = lib.after(0, black, 5);
        let back = lib.needed(mid, Bw::WHITE);
        assert!((1..24).contains(&back), "{back}");
        assert!(lib.after(mid, lib.push(Bw::WHITE, back), u32::from(back)) < 8);
    }

    #[test]
    fn mask_passes_pure_tones() {
        let lib = bw();
        for (x, y) in [(0, 0), (1, 0), (63, 63), (799, 599)] {
            let t = crate::mask::threshold(x, y);
            assert_eq!(lib.tone(0, t), Bw::BLACK);
            assert_eq!(lib.tone(255, t), Bw::WHITE);
        }
    }
}
