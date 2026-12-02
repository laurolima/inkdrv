//! `inkctl selfbench [ROUNDS]`: the engine's full-screen costs on this CPU, in
//! userspace, without the driver or the display (safe while KOReader holds
//! /dev/inkdrv). Two text-like pages alternate, as page turns do: ingest of
//! the whole screen, the commit tick that starts the LUT, and the park tick
//! after it completes. Black and white, then 8 grays.
//!
//! The WB here is ordinary cached memory; in the driver it is uncached, so
//! the real commit pays somewhat more for its row bursts.

use inkcore::engine::{Engine, Planes};
use inkcore::geom::{FB_BYTES, FB_STRIDE, PIXELS, Rect};
use inkcore::gray::Gray8;
use inkcore::seq::{Bw, Library};
use std::time::Instant;

/// A page of text-like strokes: 12x20 glyph cells, 2..4 strokes of 1..3 px,
/// with an antialiased edge when `aa`.
fn page(seed: u32, aa: bool) -> Vec<u8> {
    let mut fb = vec![0xFFu8; FB_BYTES];
    let mut s = seed | 1;
    let mut rnd = |n: u32| {
        s ^= s << 13;
        s ^= s >> 17;
        s ^= s << 5;
        s % n
    };
    for cy in (40..760).step_by(24) {
        for cx in (30..570).step_by(12) {
            if rnd(8) == 0 {
                continue; // a space
            }
            for _ in 0..2 + rnd(3) {
                let vertical = rnd(2) == 0;
                let (x0, y0) = (cx + rnd(9) as usize, cy + rnd(16) as usize);
                let (w, h) = if vertical { (1 + rnd(3) as usize, 4 + rnd(12) as usize) } else { (3 + rnd(8) as usize, 1 + rnd(2) as usize) };
                for y in y0..(y0 + h).min(800) {
                    for x in x0..(x0 + w).min(600) {
                        fb[y * FB_STRIDE + x] = 0;
                    }
                    if aa && x0 + w < 600 {
                        fb[y * FB_STRIDE + x0 + w] = fb[y * FB_STRIDE + x0 + w].min(150);
                    }
                }
            }
        }
    }
    fb
}

fn bench<L: Library + Copy>(name: &str, engine: &mut Engine<L>, pages: &[Vec<u8>; 2], rounds: usize) {
    let (mut wb, mut wbs) = (vec![0u16; PIXELS], vec![0u16; PIXELS]);
    let (mut tgt, mut lvl, mut dc) = (vec![0u8; PIXELS], vec![0u8; PIXELS], vec![0i8; PIXELS]);
    let mut p = Planes { wb: &mut wb, wbs: &mut wbs, tgt: &mut tgt, lvl: &mut lvl, dc: &mut dc };
    engine.import(&mut p, &pages[0], false);
    let (mut ingest, mut commit, mut park, mut started) = (0.0, 0.0, 0.0, 0u64);
    let mut frame = 0u32;
    for r in 0..rounds {
        let shadow = &pages[(r + 1) % 2];
        let t = Instant::now();
        engine.ingest(&mut p, shadow, Rect::FULL, false);
        ingest += t.elapsed().as_secs_f64();
        let t = Instant::now();
        let lut = engine.tick(&mut p, 0, frame, true);
        commit += t.elapsed().as_secs_f64();
        let before = engine.stats().px_started;
        started += u64::from(before);
        frame += 40; // the LUT has run
        let done = lut.map_or(0, |l| 1u64 << l.get());
        let t = Instant::now();
        engine.tick(&mut p, done, frame, false);
        park += t.elapsed().as_secs_f64();
    }
    let n = rounds as f64;
    let changed = engine.stats().px_started as f64 / n;
    println!(
        "{name}: ingest {:.2} ms, commit {:.2} ms, park {:.2} ms per full-screen turn ({:.0} px changed each)",
        ingest / n * 1e3, commit / n * 1e3, park / n * 1e3, changed
    );
    let _ = started;
}

pub fn selfbench(rounds: usize) {
    let rounds = rounds.max(2);
    let pages_bw = [page(1, false), page(2, false)];
    let pages_gray = [page(1, true), page(2, true)];
    // SAFETY: all-zero bytes are a valid Engine before init (engine.rs, seq.rs, gray.rs).
    let mut bw: Box<Engine<Bw>> = unsafe { Box::new_zeroed().assume_init() };
    bw.lib_mut().init(28, 24);
    bw.init(40);
    bench("bw  ", &mut bw, &pages_bw, rounds);
    // SAFETY: as above.
    let mut gray: Box<Engine<Gray8>> = unsafe { Box::new_zeroed().assume_init() };
    gray.lib_mut().init();
    gray.init(40);
    bench("gray", &mut gray, &pages_gray, rounds);
}
