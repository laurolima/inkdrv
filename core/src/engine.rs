//! The drive engine: targets in, working-buffer entries and LUT starts out.
//!
//! Per pixel it keeps `tgt` (the tone the app wants), `wbs` (a cached copy of
//! its WB entry) and `lvl` (the ink level when its current push began). A
//! pixel is written only when its target differs from the tone its row drives
//! to, so unchanged pixels are never driven. A pixel mid-push that gets a new
//! target is retargeted at once (Paperboy-style): its level is estimated from
//! how far its push got, and it gets exactly the push that takes that level
//! to the new tone, on the LUT that starts this frame.
//!
//! All-zero memory is a valid `Engine` once `init` has run (kernel allocation).

use crate::geom::{FB_STRIDE, PANEL_H, PANEL_W, PIXELS, Rect, TILE, tile_of, tile_rows};
use crate::luts::Luts;
use crate::mask;
use crate::seq::{Library, Plan};
use crate::tiles::TileSet;
use crate::wb::{Entry, Lut, Row};

fn clamp_dc(v: i32) -> i8 {
    v.clamp(i32::from(i8::MIN), i32::from(i8::MAX)) as i8
}

/// The per-pixel planes, all PIXELS long, in panel order.
pub struct Planes<'a> {
    /// The EPDC's working buffer (uncached; write-only from here).
    pub wb: &'a mut [u16],
    /// Cached copy of `wb`.
    pub wbs: &'a mut [u16],
    /// Target tone per pixel.
    pub tgt: &'a mut [u8],
    /// Ink level when the pixel's current push began.
    pub lvl: &'a mut [u8],
    /// Net drive per pixel, frames (+ toward black): paid back at the rails.
    pub dc: &'a mut [i8],
}

impl Planes<'_> {
    pub fn valid(&self) -> bool {
        [self.wb.len(), self.wbs.len(), self.tgt.len(), self.lvl.len(), self.dc.len()].iter().all(|&n| n == PIXELS)
    }

    fn set(&mut self, i: usize, e: Entry) {
        if let (Some(c), Some(h)) = (self.wbs.get_mut(i), self.wb.get_mut(i)) {
            *c = e.0;
            *h = e.0;
        }
    }

}

#[derive(Clone, Copy, Default, Debug)]
#[repr(C)]
pub struct Stats {
    pub ticks: u32,
    pub luts_started: u32,
    pub px_started: u32,
    pub px_parked: u32,
    pub px_retargeted: u32,
    pub lut_starve: u32,
    pub px_ingested: u32,
    pub active_luts: u32,
}

pub struct Engine<L> {
    lib: L,
    luts: Luts,
    dirty: TileSet,
    stats: Stats,
    /// Pixels a LUT may start (0: no cap). A low battery can't take the
    /// inrush of a full-screen start; the rest waits for the next frames.
    start_cap: u32,
    /// `lib.tone_of` for every row: commit scans mostly unchanged pixels,
    /// so one lookup instead of a decode per pixel.
    tones: [u8; Row::COUNT as usize],
}

impl<L: Library> Engine<L> {
    /// `lib` must already be initialised (via `lib_mut`); it stays in place.
    /// `lib` must be initialised first (its rows' tones are tabulated here).
    pub fn init(&mut self, lut_cap: u8) {
        self.luts.init(lut_cap);
        self.dirty.clear();
        self.stats = Stats::default();
        self.start_cap = 0;
        for (r, t) in self.tones.iter_mut().enumerate() {
            *t = Row::new(r as u16).map_or(0, |row| self.lib.tone_of(row));
        }
    }

    /// At most `cap` pixel starts per LUT (whole tiles; 0 = no cap).
    pub fn set_start_cap(&mut self, cap: u32) {
        self.start_cap = cap;
    }

    pub fn lib_mut(&mut self) -> &mut L {
        &mut self.lib
    }

    pub fn lib(&self) -> &L {
        &self.lib
    }

    /// Takes over a panel that shows `shadow`: every pixel settled, nothing to drive.
    pub fn import(&mut self, p: &mut Planes, shadow: &[u8], invert: bool) {
        self.scan(p, shadow, Rect::FULL, invert, true);
        self.dirty.clear();
    }

    /// Takes over from the stock driver: its working buffer `stock` (panel
    /// order) records what the panel shows in each entry's NP field (bits
    /// 7..4, the 4-bit gray of its last update; hw-facts "WB layout"). Black
    /// and white pixels settle at their tone; a gray (antialiased text, lines,
    /// images) parks as that gray, which matches no target: whatever new
    /// content covers it, it gets a full push. Nothing is driven until then.
    pub fn import_stock(&mut self, p: &mut Planes, stock: &[u16]) {
        for (i, &e) in stock.iter().enumerate().take(PIXELS) {
            let row = self.lib.row_from_stock((e >> 4 & 15) as u8, (e & 15) as u8);
            if let Some(t) = p.tgt.get_mut(i) {
                *t = self.lib.tone_of(row);
            }
            p.set(i, Entry::new(Lut::PARK, row));
        }
        self.dirty.clear();
    }

    /// Hands the panel state back: each pixel's tone into the stock working
    /// buffer's NP and CP fields (LUT and PTS kept), as a stock update leaves
    /// them, so the stock driver's next update starts from what is shown.
    /// Only while quiescent: every pixel is parked and its row names its tone.
    pub fn export_stock(&self, p: &Planes, stock: &mut [u16]) {
        for (s, &c) in stock.iter_mut().zip(p.wbs.iter()) {
            let row = Entry(c).row();
            *s = (*s & 0xFF00) | u16::from(self.lib.row_y4(row)) << 4 | u16::from(self.lib.row_cp(row));
        }
    }

    /// New content in framebuffer rect `r`; returns how many targets changed.
    pub fn ingest(&mut self, p: &mut Planes, shadow: &[u8], r: Rect, invert: bool) -> u32 {
        let n = r.clip().map_or(0, |r| self.scan(p, shadow, r, invert, false));
        self.stats.px_ingested = self.stats.px_ingested.wrapping_add(n);
        n
    }

    /// One frame (`frame` = frame ends counted so far): retire completed LUTs
    /// (`completed` bit n = LUT n), then, if `commit`, put dirty pixels on a
    /// fresh LUT. Returns the LUT to start.
    pub fn tick(&mut self, p: &mut Planes, completed: u64, frame: u32, commit: bool) -> Option<Lut> {
        self.stats.ticks = self.stats.ticks.wrapping_add(1);
        (0..64).filter(|n| completed >> n & 1 == 1).filter_map(|n| Lut::new(n as u8)).for_each(|l| self.luts.complete(l));
        self.park(p);
        let started = if commit { self.commit(p, frame) } else { None };
        self.stats.active_luts = self.luts.active_count() as u32;
        started
    }

    pub fn idle(&self) -> bool {
        self.dirty.is_empty() && self.luts.quiescent()
    }

    pub fn quiescent(&self) -> bool {
        self.luts.quiescent()
    }

    pub fn stats(&self) -> Stats {
        self.stats
    }

    /// Framebuffer rect -> targets. Framebuffer column px is panel row
    /// y = 599 - px and fb rows are panel x, so the rect is handled in 16x16
    /// blocks aligned to tiles: 16 fb row slices are copied into a local block
    /// (contiguous reads), and each panel row is emitted from one block column
    /// (contiguous writes). Each block column is one tile, marked once.
    /// `settle` marks every pixel settled at its tone (import); otherwise only
    /// changed pixels count. Returns the targets changed.
    fn scan(&mut self, p: &mut Planes, shadow: &[u8], r: Rect, invert: bool, settle: bool) -> u32 {
        let flip = if invert { 0xFF } else { 0 };
        let (x0, x1, y0, y1) = (r.x as usize, (r.x + r.w) as usize, r.y as usize, (r.y + r.h) as usize);
        let mut changed = 0;
        // Transposed: cols[k] is fb column c + k over fb rows a..b, i.e. the
        // panel row segment it becomes, contiguous for emit.
        let mut cols = [[0xFFu8; TILE]; TILE];
        for band in (y0 & !(TILE - 1)..y1).step_by(TILE) {
            let (a, b) = (band.max(y0), (band + TILE).min(y1));
            for c in (x0..x1).step_by(TILE) {
                let w = TILE.min(x1 - c);
                for (j, fb_row) in (a..b).enumerate() {
                    let src = shadow.get(fb_row * FB_STRIDE + c..fb_row * FB_STRIDE + c + w).unwrap_or(&[]);
                    for (col, &s) in cols.iter_mut().zip(src) {
                        if let Some(d) = col.get_mut(j) {
                            *d = s ^ flip;
                        }
                    }
                }
                for (k, px) in (c..c + w).enumerate() {
                    if let Some(col) = cols.get(k) {
                        changed += self.emit(p, col, PANEL_H - 1 - px, a, b, settle);
                    }
                }
            }
        }
        changed
    }

    /// Writes panel row `y`, x a..b, from `col` (its source grays); returns changes.
    fn emit(&mut self, p: &mut Planes, col: &[u8; TILE], y: usize, a: usize, b: usize, settle: bool) -> u32 {
        let row = y * PANEL_W;
        let Some(tgt) = p.tgt.get_mut(row + a..row + b) else { return 0 };
        let thresholds = mask::row(y).get(a % mask::SIZE..).unwrap_or(&[]);
        let mut column = 0;
        for ((t, &gray), &thr) in tgt.iter_mut().zip(col).zip(thresholds) {
            let tone = self.lib.tone(gray, thr);
            column += u32::from(settle || *t != tone);
            *t = tone;
        }
        if settle {
            for i in row + a..row + b {
                let tone = p.tgt.get(i).copied().unwrap_or(0);
                p.set(i, Entry::new(Lut::PARK, self.lib.row_to(tone)));
            }
        }
        if column > 0 {
            self.dirty.insert(tile_of(row + a));
        }
        column
    }

    fn park(&mut self, p: &mut Planes) {
        while let Some(lut) = self.luts.draining() {
            let mut next = 0;
            while let Some(t) = self.luts.owned(lut).and_then(|o| o.next_from(next)) {
                next = t + 1;
                // Per tile row: park in the cached copy, then one burst to the
                // uncached WB (as commit does) instead of a store per pixel.
                for span in tile_rows(t) {
                    let Some(wbs) = p.wbs.get_mut(span.clone()) else { continue };
                    let mut n = 0u32;
                    for c in wbs.iter_mut() {
                        let e = Entry(*c);
                        if e.lut() == lut {
                            *c = e.parked().0;
                            n += 1;
                        }
                    }
                    if n > 0 {
                        if let (Some(hw), Some(src)) = (p.wb.get_mut(span.clone()), p.wbs.get(span)) {
                            hw.copy_from_slice(src);
                        }
                        self.stats.px_parked = self.stats.px_parked.wrapping_add(n);
                    }
                }
            }
            self.luts.free(lut);
        }
    }

    fn commit(&mut self, p: &mut Planes, frame: u32) -> Option<Lut> {
        if self.dirty.is_empty() {
            return None;
        }
        let Some(lut) = self.luts.reserve() else {
            self.stats.lut_starve = self.stats.lut_starve.wrapping_add(1);
            return None;
        };
        let (mut started, mut next) = (0u32, 0);
        while let Some(t) = self.dirty.next_from(next) {
            next = t + 1;
            let n = self.commit_tile(p, t, lut, frame);
            if n > 0 {
                self.luts.own(lut, t);
                started += n;
            }
            self.dirty.remove(t);
            if self.start_cap > 0 && started >= self.start_cap {
                break; // the remaining dirty tiles start on the next frames' LUTs
            }
        }
        if started == 0 {
            return None;
        }
        self.luts.start(lut, frame);
        self.stats.luts_started = self.stats.luts_started.wrapping_add(1);
        self.stats.px_started = self.stats.px_started.wrapping_add(started);
        Some(lut)
    }

    /// Starts (or retargets) every pixel of tile `t` whose target differs from
    /// where its row drives it; returns the pixels put on `lut`. Each tile
    /// row's spans are borrowed once; a settled pixel flipping tone (the
    /// common case) takes the full push without consulting the model.
    fn commit_tile(&mut self, p: &mut Planes, t: usize, lut: Lut, frame: u32) -> u32 {
        let mut n = 0;
        for span in tile_rows(t) {
            let (Some(wbs), Some(tgt), Some(lvl), Some(dcs)) = (
                p.wbs.get_mut(span.clone()),
                p.tgt.get(span.clone()),
                p.lvl.get_mut(span.clone()),
                p.dc.get_mut(span.clone()),
            ) else {
                continue;
            };
            let mut touched = false;
            for (((cached, &want), lv), dc) in wbs.iter_mut().zip(tgt).zip(lvl.iter_mut()).zip(dcs.iter_mut()) {
                let e = Entry(*cached);
                let tone = self.tones.get(usize::from(e.row().get())).copied().unwrap_or(0);
                if tone == want {
                    continue;
                }
                let moving = !e.is_parked();
                let level = if moving {
                    self.stats.px_retargeted = self.stats.px_retargeted.wrapping_add(1);
                    let delivered = self.luts.delivered(e.lut(), frame);
                    // The interrupted push's undelivered frames never drove: take their DC back.
                    let planned = self.lib.drive(e.row());
                    let undelivered = (planned.abs() - delivered.min(i32::MAX as u32) as i32).max(0);
                    *dc = clamp_dc(i32::from(*dc) - planned.signum() * undelivered);
                    self.lib.after(*lv, e.row(), delivered)
                } else {
                    self.lib.shows(e.row())
                };
                let next = match self.lib.plan(e.row(), moving, level, want) {
                    Plan::Park(row) => Entry::new(Lut::PARK, row),
                    Plan::Drive(row) => {
                        let row = self.lib.balance(row, i32::from(*dc));
                        *dc = clamp_dc(i32::from(*dc) + self.lib.drive(row));
                        Entry::new(lut, row)
                    }
                };
                *cached = next.0;
                touched = true;
                if !next.is_parked() {
                    *lv = level;
                    n += 1;
                }
            }
            // The WB is uncached: one 32-byte burst per row instead of 16 halfword stores.
            if let (true, Some(hw), Some(src)) = (touched, p.wb.get_mut(span.clone()), p.wbs.get(span)) {
                hw.copy_from_slice(src);
            }
        }
        n
    }
}
