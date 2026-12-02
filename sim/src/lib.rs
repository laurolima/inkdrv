//! inksim: a host model of the EPDC as measured in docs/hw-facts.md, driven
//! by the real engine, with the plan's invariants checked on every frame.
//!
//! Modelled facts: the TCE drives every pixel whose WB entry names an active
//! LUT, anywhere on the panel (P2); the driver ticks late in a frame, so a LUT
//! started in a tick runs from the very next frame (P4), for `frames` frames,
//! then completes (IRQ1/IRQ2 bit); entries are never written back (P8). The
//! ink follows the library's own response model: a driven pixel is at
//! `after(level at its LUT start, row, frames delivered)`.
#![allow(clippy::indexing_slicing, clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use inkcore::engine::{Engine, Planes};
use inkcore::geom::{FB_BYTES, FB_STRIDE, PIXELS, Rect};
use inkcore::gray::Gray8;
use inkcore::seq::{Bw, Library};
use inkcore::wb::Entry;
use inkcore::wfm::{self, Code};

pub struct Epdc {
    pub wb: Vec<u16>,
    blob: Vec<u8>,
    frames: i32,
    /// Frames each LUT has run (None = idle).
    run: [Option<i32>; 64],
    /// Ink level per pixel, 0 white ..= 255 black.
    pub level: Vec<u8>,
    /// Level when the pixel's current LUT started.
    start_level: Vec<u8>,
    /// Pixels the panel drove in the last frame.
    pub driven: usize,
    /// Most pixels any one LUT start carried.
    pub max_lut_pixels: usize,
}

impl Epdc {
    pub fn new(lib: &impl Library) -> Epdc {
        let frames = lib.frames();
        let mut blob = vec![0; wfm::size(frames)];
        wfm::build(&mut blob, frames, |r, f| lib.code(r, f)).unwrap();
        Epdc { wb: vec![0; PIXELS], blob, frames: frames as i32, run: [None; 64], level: vec![0; PIXELS], start_level: vec![0; PIXELS], driven: 0, max_lut_pixels: 0 }
    }

    /// UPD_CTRL. Every pixel tagged with `lut` must have been written this
    /// tick (`fresh`), or the start replays a stale pixel (P3); and none may
    /// already be at the level its push aims for.
    pub fn start(&mut self, lut: inkcore::wb::Lut, fresh: &[bool], lib: &impl Library) {
        let n = lut.get() as usize;
        assert!(self.run[n].is_none(), "LUT {n} started while running");
        let mut on_lut = 0;
        for i in 0..PIXELS {
            let e = Entry(self.wb[i]);
            if e.lut() == lut {
                on_lut += 1;
                assert!(fresh[i], "LUT {n} start replays stale pixel {i}");
                assert_ne!(self.level[i], lib.shows(e.row()), "pixel {i} pushed toward the level it shows");
                self.start_level[i] = self.level[i];
            }
        }
        self.max_lut_pixels = self.max_lut_pixels.max(on_lut);
        self.run[n] = Some(0);
    }

    /// One panel frame; returns the completion bits (IRQ1/IRQ2).
    pub fn frame(&mut self, lib: &impl Library) -> u64 {
        self.driven = 0;
        for i in 0..PIXELS {
            let e = Entry(self.wb[i]);
            let Some(f) = self.run.get(e.lut().get() as usize).copied().flatten().filter(|&f| f >= 0) else {
                continue;
            };
            if wfm::code_at(&self.blob, e.row(), f as usize).unwrap() == Code::Hold {
                continue;
            }
            self.level[i] = lib.after(self.start_level[i], e.row(), f as u32 + 1);
            self.driven += 1;
        }
        let mut done = 0u64;
        for (n, r) in self.run.iter_mut().enumerate() {
            if let Some(f) = r {
                *f += 1;
                if *f == self.frames {
                    *r = None;
                    done |= 1 << n;
                }
            }
        }
        done
    }

    pub fn running(&self) -> usize {
        self.run.iter().flatten().count()
    }
}

/// The engine's view of a rig's planes (disjoint borrows of its fields).
macro_rules! planes {
    ($rig:expr) => {
        Planes { wb: &mut $rig.epdc.wb, wbs: &mut $rig.wbs, tgt: &mut $rig.tgt, lvl: &mut $rig.lvl, dc: &mut $rig.dc }
    };
}

/// Engine + emulated EPDC + the app's shadow framebuffer.
pub struct Rig<L> {
    pub engine: Box<Engine<L>>,
    pub epdc: Epdc,
    pub wbs: Vec<u16>,
    pub tgt: Vec<u8>,
    pub lvl: Vec<u8>,
    pub dc: Vec<i8>,
    pub shadow: Vec<u8>,
    pub frame: u32,
    pending: u64,
    pub max_running: usize,
    /// Largest |ink - target level| a converged pixel may show.
    pub tol: u8,
}

impl Rig<Bw> {
    /// Black and white: pushes land exactly on the rails.
    pub fn new(lut_cap: u8) -> Rig<Bw> {
        // SAFETY: all-zero memory is a valid Engine before init (engine.rs, seq.rs).
        let mut engine: Box<Engine<Bw>> = unsafe { Box::new_zeroed().assume_init() };
        engine.lib_mut().init(28, 24); // the module defaults (kmod/c/ink_main.c)
        Rig::build(engine, lut_cap, 0)
    }
}

impl Rig<Gray8> {
    /// Eight tones. The panel here follows the library's estimate model (one
    /// mean restart dead time), while its table pushes were chosen with the
    /// per-approach dead times and corrected on the real panel; the two
    /// disagree by up to ~0.5 tone, and the sim carries actual levels from one
    /// transition to the next, where the table assumes each start sits on its
    /// tone, so misses add up along a chain (here up to ~0.9 tone). Tolerance
    /// 36 = 1 tone: this checks the engine's logic. Landing accuracy, chains
    /// included, is the camera's job (docs/phase5); if the panel drifts along
    /// chains too, the engine should track each pixel's estimated level.
    pub fn gray(lut_cap: u8) -> Rig<Gray8> {
        // SAFETY: all-zero memory is a valid Engine before init (engine.rs, gray.rs).
        let mut engine: Box<Engine<Gray8>> = unsafe { Box::new_zeroed().assume_init() };
        engine.lib_mut().init();
        Rig::build(engine, lut_cap, 36)
    }
}

impl<L: Library + Copy> Rig<L> {
    fn build(mut engine: Box<Engine<L>>, lut_cap: u8, tol: u8) -> Rig<L> {
        engine.init(lut_cap);
        let epdc = Epdc::new(engine.lib());
        let mut rig = Rig {
            engine,
            epdc,
            wbs: vec![0; PIXELS],
            tgt: vec![0; PIXELS],
            lvl: vec![0; PIXELS],
            dc: vec![0; PIXELS],
            shadow: vec![0xFF; FB_BYTES],
            frame: 0,
            pending: 0,
            max_running: 0,
            tol,
        };
        let shadow = rig.shadow.clone();
        rig.engine.import(&mut planes!(rig), &shadow, false);
        let lib = *rig.engine.lib();
        rig.epdc.level = rig.tgt.iter().map(|&t| lib.shows(lib.row_to(t))).collect();
        rig
    }

    pub fn submit(&mut self, r: Rect) -> u32 {
        let shadow = std::mem::take(&mut self.shadow);
        let n = self.engine.ingest(&mut planes!(self), &shadow, r, false);
        self.shadow = shadow;
        n
    }

    /// One frame: engine tick (commit + start), then the panel frame.
    pub fn step(&mut self) {
        let before = self.epdc.wb.clone();
        let done = std::mem::take(&mut self.pending);
        let lib = *self.engine.lib();
        if let Some(lut) = self.engine.tick(&mut planes!(self), done, self.frame, true) {
            let fresh: Vec<bool> = before.iter().zip(&self.epdc.wb).map(|(a, b)| a != b).collect();
            self.epdc.start(lut, &fresh, &lib);
        }
        assert_eq!(self.wbs, self.epdc.wb, "cached WB copy diverged");
        self.max_running = self.max_running.max(self.epdc.running());
        self.pending = self.epdc.frame(&lib);
        self.frame += 1;
    }

    /// Steps until the engine is idle; panics after `limit` frames.
    pub fn settle(&mut self, limit: usize) -> usize {
        for n in 0..limit {
            if self.engine.idle() && self.epdc.running() == 0 && self.pending == 0 {
                return n;
            }
            self.step();
        }
        panic!("not idle after {limit} frames");
    }

    /// Every pixel is parked, records its target, and its ink is within `tol` of it.
    pub fn assert_converged(&self) {
        let lib = self.engine.lib();
        for i in 0..PIXELS {
            let e = Entry(self.epdc.wb[i]);
            assert!(e.is_parked(), "pixel {i} still tagged {:?}", e.lut());
            assert_eq!(lib.tone_of(e.row()), self.tgt[i], "pixel {i} records the wrong tone");
            let want = lib.shows(lib.row_to(self.tgt[i]));
            assert!(self.epdc.level[i].abs_diff(want) <= self.tol, "pixel {i} ink {} not at its target {want}", self.epdc.level[i]);
        }
    }

    /// Paints framebuffer rect `r` with gray `v`.
    pub fn paint(&mut self, r: Rect, v: u8) {
        let r = r.clip().unwrap();
        for y in r.y..r.y + r.h {
            let row = y as usize * FB_STRIDE;
            self.shadow[row + r.x as usize..row + (r.x + r.w) as usize].fill(v);
        }
    }
}

/// xorshift32, enough for reproducible test workloads.
pub struct Rng(pub u32);

impl Rng {
    pub fn next(&mut self) -> u32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        self.0
    }

    pub fn below(&mut self, n: u32) -> u32 {
        self.next() % n
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn single_change_runs_once_and_settles() {
        let mut rig = Rig::new(40);
        let r = Rect { x: 10, y: 20, w: 30, h: 40 };
        rig.paint(r, 0);
        assert_eq!(rig.submit(r), 1200);
        let frames = rig.settle(100);
        assert_eq!(frames, rig.engine.lib().frames() + 1, "the start tick, then the run");
        rig.assert_converged();
        let s = rig.engine.stats();
        assert_eq!((s.luts_started, s.px_started, s.px_parked, s.px_retargeted), (1, 1200, 1200, 0));
    }

    #[test]
    fn stock_round_trip_keeps_the_picture() {
        let mut rig = Rig::new(40);
        let r = Rect { x: 100, y: 200, w: 64, h: 48 };
        rig.paint(r, 0);
        rig.submit(r);
        rig.settle(100);
        // Hand back into a stock WB whose LUT/PTS bits must survive.
        let mut stock = vec![0x3700u16; PIXELS];
        rig.engine.export_stock(&planes!(rig), &mut stock);
        assert!(stock.iter().all(|&e| e & 0xFF00 == 0x3700 && (e >> 4 & 15) == (e & 15)));
        let black = stock.iter().filter(|&&e| e & 0xFF == 0x00).count();
        assert_eq!((black, stock.iter().filter(|&&e| e & 0xFF == 0xFF).count()), (64 * 48, PIXELS - 64 * 48));
        // Take over again from it: same targets, nothing to drive.
        let want = rig.tgt.clone();
        rig.tgt.fill(9);
        rig.engine.import_stock(&mut planes!(rig), &stock);
        assert_eq!(rig.tgt, want);
        assert_eq!(rig.submit(Rect::FULL), 0, "the shadow already shows");
    }

    #[test]
    fn stock_grays_are_driven_by_any_new_content_and_kept_otherwise() {
        let mut rig = Rig::new(40);
        // The stock driver left a light and a dark gray (antialiased text) in a
        // white page: fb (10, 20) and (11, 20), panel x 20, y 589 and 588.
        let mut stock = vec![0x37FFu16; PIXELS];
        let (light, dark) = (589 * 800 + 20, 588 * 800 + 20);
        stock[light] = 0x37CC;
        stock[dark] = 0x3733;
        rig.engine.import_stock(&mut planes!(rig), &stock);
        rig.epdc.level[light] = 51;
        rig.epdc.level[dark] = 204;
        assert_eq!((rig.tgt[light], rig.tgt[dark]), (Bw::STOCK_GRAY, Bw::STOCK_GRAY));
        // Untouched, they go back to the stock driver as the same grays.
        let mut out = stock.clone();
        rig.engine.export_stock(&planes!(rig), &mut out);
        assert_eq!((out[light], out[dark], out[0]), (0x37CC, 0x3733, 0x37FF));
        // New white content over them (the shadow is white): both are pushed white.
        let r = Rect { x: 8, y: 16, w: 8, h: 8 };
        assert_eq!(rig.submit(r), 2, "the grays match no target, so both count as changed");
        rig.settle(100);
        rig.assert_converged();
        assert_eq!(rig.engine.stats().px_started, 2, "only the two grays move");
        rig.engine.export_stock(&planes!(rig), &mut out);
        assert_eq!((out[light], out[dark]), (0x37FF, 0x37FF));
    }

    #[test]
    fn unchanged_content_drives_nothing() {
        let mut rig = Rig::new(40);
        assert_eq!(rig.submit(Rect::FULL), 0);
        rig.step();
        assert_eq!(rig.engine.stats().luts_started, 0);
    }

    #[test]
    fn mid_gray_is_dithered_not_flat() {
        let mut rig = Rig::new(40);
        rig.paint(Rect::FULL, 128);
        let n = rig.submit(Rect::FULL);
        assert!((230_000..250_000).contains(&n), "about half the panel turns black: {n}");
        rig.settle(100);
        rig.assert_converged();
    }

    #[test]
    fn retarget_reverses_mid_push_and_lands_exactly() {
        let mut rig = Rig::new(40);
        let r = Rect { x: 100, y: 100, w: 64, h: 64 };
        rig.paint(r, 0);
        rig.submit(r);
        for _ in 0..6 {
            rig.step();
        }
        rig.paint(r, 0xFF);
        rig.submit(r);
        rig.settle(100);
        rig.assert_converged();
        assert_eq!(rig.engine.stats().px_retargeted, 64 * 64);
    }

    #[test]
    fn retarget_storm_converges() {
        let mut rig = Rig::new(40);
        let mut rng = Rng(7);
        let r = Rect { x: 200, y: 300, w: 96, h: 96 };
        for i in 0..120u32 {
            rig.paint(r, if i % 2 == 0 { 0 } else { 0xFF });
            rig.submit(r);
            for _ in 0..1 + rng.below(5) {
                rig.step();
            }
        }
        rig.settle(100);
        rig.assert_converged();
        assert!(rig.engine.stats().px_retargeted > 0);
    }

    #[test]
    fn moving_square_never_drives_unchanged_pixels() {
        let mut rig = Rig::new(40);
        let (mut x, mut y, mut dx, mut dy) = (0i32, 0i32, 7i32, 5i32);
        for _ in 0..240 {
            let old = Rect { x: x as u32, y: y as u32, w: 80, h: 80 };
            rig.paint(old, 0xFF);
            (x, y) = (x + dx, y + dy);
            if !(0..=520).contains(&x) { dx = -dx; x += 2 * dx; }
            if !(0..=720).contains(&y) { dy = -dy; y += 2 * dy; }
            let new = Rect { x: x as u32, y: y as u32, w: 80, h: 80 };
            rig.paint(new, 0);
            rig.submit(old);
            rig.submit(new);
            rig.step();
            rig.step();
        }
        rig.settle(200);
        rig.assert_converged();
        assert!(rig.max_running <= 40);
    }

    /// Long randomized run (cargo test --release -p inksim -- --ignored).
    #[test]
    #[ignore]
    fn soak_random_workload() {
        let mut rig = Rig::new(40);
        let mut rng = Rng(0xDEAD_BEEF);
        for _ in 0..20_000 {
            for _ in 0..rng.below(4) {
                let r = Rect { x: rng.below(600), y: rng.below(800), w: rng.below(160) + 1, h: rng.below(160) + 1 };
                rig.paint(r, (rng.below(256)) as u8);
                rig.submit(r);
            }
            rig.step();
        }
        rig.settle(500);
        rig.assert_converged();
        assert_eq!(rig.engine.stats().lut_starve, 0);
    }

    #[test]
    fn random_rects_with_a_tight_lut_ring_converge() {
        let mut rig = Rig::new(3);
        let mut rng = Rng(0x1234_5678);
        for _ in 0..150 {
            let r = Rect { x: rng.below(600), y: rng.below(800), w: rng.below(200) + 1, h: rng.below(200) + 1 };
            rig.paint(r, if rng.below(2) == 0 { 0 } else { 0xFF });
            rig.submit(r);
            rig.step();
        }
        rig.settle(2000);
        rig.assert_converged();
        assert!(rig.engine.stats().lut_starve > 0, "a 3-LUT ring must starve under this load");
    }

    /// The gray value whose tone is `t` (8 tones), at the middle of its band.
    fn gray_of(t: u8) -> u8 {
        (255 - (u32::from(t) * 255 / 7)) as u8
    }

    #[test]
    fn gray_tour_of_all_tones_lands_every_time() {
        let mut rig = Rig::gray(40);
        let r = Rect { x: 40, y: 64, w: 96, h: 80 };
        let mut worst = 0;
        for t in [3, 6, 1, 5, 0, 7, 2, 4, 6, 3, 1, 4, 7, 0] {
            rig.paint(r, gray_of(t));
            rig.submit(r);
            rig.settle(200);
            rig.assert_converged();
            let lib = *rig.engine.lib();
            for y in 0..600usize {
                for x in 0..800usize {
                    let i = y * 800 + x;
                    worst = worst.max(rig.epdc.level[i].abs_diff(lib.shows(lib.row_to(rig.tgt[i]))));
                }
            }
        }
        assert!(worst <= rig.tol, "worst miss {worst}");
    }

    #[test]
    fn gray_mid_tone_dithers_between_neighbours() {
        let mut rig = Rig::gray(40);
        rig.paint(Rect::FULL, 128);
        rig.submit(Rect::FULL);
        rig.settle(200);
        rig.assert_converged();
        let mut counts = [0usize; 8];
        rig.tgt.iter().for_each(|&t| counts[usize::from(t)] += 1);
        assert_eq!(counts.iter().filter(|&&n| n > 0).count(), 2, "{counts:?}");
        assert!(counts[3] > 100_000 && counts[4] > 100_000, "{counts:?}");
    }

    #[test]
    fn gray_unchanged_content_drives_nothing() {
        let mut rig = Rig::gray(40);
        let r = Rect { x: 0, y: 0, w: 200, h: 300 };
        rig.paint(r, 100);
        rig.submit(r);
        rig.settle(200);
        let started = rig.engine.stats().px_started;
        assert_eq!(rig.submit(Rect::FULL), 0);
        rig.settle(10);
        assert_eq!(rig.engine.stats().px_started, started);
    }

    #[test]
    fn gray_storm_with_retargets_converges() {
        let mut rig = Rig::gray(40);
        let mut rng = Rng(0x2545_F491);
        for _ in 0..300 {
            let r = Rect { x: rng.below(560), y: rng.below(760), w: 8 + rng.below(40), h: 8 + rng.below(40) };
            rig.paint(r, rng.below(256) as u8);
            rig.submit(r);
            for _ in 0..rng.below(4) {
                rig.step();
            }
        }
        rig.settle(400);
        rig.assert_converged();
        assert!(rig.engine.stats().px_retargeted > 0, "the storm must retarget");
        assert!(rig.max_running <= 40);
    }

    #[test]
    fn gray_stock_round_trip() {
        let mut rig = Rig::gray(40);
        let r = Rect { x: 100, y: 200, w: 64, h: 48 };
        rig.paint(r, gray_of(5));
        rig.submit(r);
        rig.settle(200);
        let mut stock = vec![0x3700u16; PIXELS];
        rig.engine.export_stock(&planes!(rig), &mut stock);
        let want = rig.tgt.clone();
        rig.engine.import_stock(&mut planes!(rig), &stock);
        assert_eq!(rig.tgt, want, "tones survive the hand-back");
        assert_eq!(rig.submit(Rect::FULL), 0);
        // A stock gray between our tones is a state of its own: any content drives it.
        stock[0] = 0x3755;
        rig.engine.import_stock(&mut planes!(rig), &stock);
        assert_eq!(rig.tgt[0], Gray8::STOCK_GRAY);
    }

    #[test]
    fn start_cap_spreads_a_full_screen_change_over_frames() {
        for gray in [false, true] {
            let (luts, max_lut) = if gray {
                let mut rig = Rig::gray(40);
                rig.engine.set_start_cap(120_000);
                rig.paint(Rect::FULL, 0);
                rig.submit(Rect::FULL);
                rig.settle(300);
                rig.assert_converged();
                (rig.engine.stats().luts_started, rig.epdc.max_lut_pixels)
            } else {
                let mut rig = Rig::new(40);
                rig.engine.set_start_cap(120_000);
                rig.paint(Rect::FULL, 0);
                rig.submit(Rect::FULL);
                rig.settle(300);
                rig.assert_converged();
                (rig.engine.stats().luts_started, rig.epdc.max_lut_pixels)
            };
            assert_eq!(luts, 4, "480 000 pixels at 120 000 per LUT");
            assert!(max_lut <= 120_000 + 256, "{max_lut}");
        }
    }

    fn max_dc<L>(rig: &Rig<L>) -> i32 {
        rig.dc.iter().map(|&d| i32::from(d).abs()).max().unwrap_or(0)
    }

    #[test]
    fn dc_stays_balanced_in_black_and_white() {
        // 28 black vs 24 white frames would leave +4 per cycle (160 after 40).
        let mut rig = Rig::new(40);
        let r = Rect { x: 50, y: 50, w: 64, h: 64 };
        for k in 0..80 {
            rig.paint(r, if k % 2 == 0 { 0 } else { 255 });
            rig.submit(r);
            rig.settle(100);
        }
        rig.assert_converged();
        assert!(max_dc(&rig) <= 8, "dc {}", max_dc(&rig));
    }

    #[test]
    fn dc_stays_bounded_in_gray_tours() {
        let mut rig = Rig::gray(40);
        let r = Rect { x: 40, y: 64, w: 64, h: 64 };
        for _ in 0..6 {
            for t in [3, 6, 1, 7, 5, 2, 0, 4, 7, 0] {
                rig.paint(r, gray_of(t));
                rig.submit(r);
                rig.settle(200);
            }
        }
        rig.assert_converged();
        assert!(max_dc(&rig) <= 31, "dc {}", max_dc(&rig));
    }

    #[test]
    fn dc_stays_bounded_under_retarget_storms() {
        for gray in [false, true] {
            let mut rng = Rng(0x1234_5678);
            let worst = if gray {
                let mut rig = Rig::gray(40);
                for _ in 0..400 {
                    let r = Rect { x: rng.below(560), y: rng.below(760), w: 8 + rng.below(40), h: 8 + rng.below(40) };
                    rig.paint(r, [0u8, 255, rng.below(256) as u8][rng.below(3) as usize]);
                    rig.submit(r);
                    for _ in 0..rng.below(4) {
                        rig.step();
                    }
                }
                rig.settle(400);
                rig.assert_converged();
                max_dc(&rig)
            } else {
                let mut rig = Rig::new(40);
                for _ in 0..400 {
                    let r = Rect { x: rng.below(560), y: rng.below(760), w: 8 + rng.below(40), h: 8 + rng.below(40) };
                    rig.paint(r, [0u8, 255][rng.below(2) as usize]);
                    rig.submit(r);
                    for _ in 0..rng.below(4) {
                        rig.step();
                    }
                }
                rig.settle(400);
                rig.assert_converged();
                max_dc(&rig)
            };
            println!("{} storm: max |dc| {worst}", if gray { "gray" } else { "bw" });
            assert!(worst <= 64, "{worst}");
        }
    }
}
