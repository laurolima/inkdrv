//! inkctl: drive /dev/inkdrv from the command line (tests and demos).
//! INKCTL_GRAY=1 takes the display with the 8-tone engine.
//!
//!   inkctl demo [SECONDS]   bouncing square through the driver, then stats
//!   inkctl cycles N         N hand-back cycles: draw, release, stock DU erases (stock flash every 10)
//!   inkctl bench [FLIPS]    full-screen black/white flips: worst-case ingest and commit
//!   inkctl stats            driver counters
//!   inkctl selfbench [N]    the engine's full-screen costs on this CPU, without the driver
//!   inkctl draw X Y W H INK  fills a framebuffer rect through the driver, then releases
//!   inkctl show [X Y W H]   draws fb0's content (or that rect of it) through the driver, then releases
//!   inkctl stockwb [X Y]..  the stock driver's working buffer: field histograms, entries at fb (X, Y)
#![allow(clippy::indexing_slicing)] // bounds are the fixed framebuffer geometry
#![allow(clippy::float_arithmetic)] // userspace printing only; the lint guards kernel code

mod selfbench;

use inkcore::abi::{self, Acquire, DriverStats, Submit};
use inkcore::geom::{FB_BYTES, FB_H, FB_STRIDE, FB_W, Rect, panel_index};
use std::fs::{File, OpenOptions};
use std::io::{self, Read};
use std::os::fd::AsRawFd;
use std::process::Command;
use std::time::{Duration, Instant};

struct Driver {
    file: File,
    shadow: &'static mut [u8],
}

impl Driver {
    fn open() -> io::Result<Driver> {
        let file = OpenOptions::new().read(true).write(true).open(abi::DEVICE)?;
        // SAFETY: maps the driver's FB_BYTES shadow; it lives as long as the fd,
        // which this struct owns, and nothing else maps it (single opener).
        let shadow = unsafe {
            let p = libc::mmap(std::ptr::null_mut(), FB_BYTES, libc::PROT_READ | libc::PROT_WRITE, libc::MAP_SHARED, file.as_raw_fd(), 0);
            if p == libc::MAP_FAILED {
                return Err(io::Error::last_os_error());
            }
            std::slice::from_raw_parts_mut(p.cast::<u8>(), FB_BYTES)
        };
        Ok(Driver { file, shadow })
    }

    fn ioctl<T>(&self, cmd: u32, arg: *const T) -> io::Result<i32> {
        // SAFETY: cmd and arg type come from inkcore::abi, mirrored by the kernel.
        let rc = unsafe { libc::ioctl(self.file.as_raw_fd(), cmd as _, arg) };
        if rc < 0 { Err(io::Error::last_os_error()) } else { Ok(rc) }
    }

    fn acquire(&self) -> io::Result<()> {
        // INKCTL_GRAY=1: the 8-tone engine instead of black and white.
        let gray = std::env::var("INKCTL_GRAY").is_ok_and(|v| v == "1");
        let flags = if gray { abi::FLAG_GRAY } else { 0 };
        self.ioctl(abi::IOC_ACQUIRE, &Acquire { flags, rotate: 3 }).map(drop)
    }

    fn release(&self) -> io::Result<()> {
        self.ioctl::<u8>(abi::IOC_RELEASE, std::ptr::null()).map(drop)
    }

    fn submit(&self, rects: &[Rect]) -> io::Result<i32> {
        let mut s = Submit { n: rects.len().min(abi::MAX_RECTS) as u32, ..Default::default() };
        s.rects[..rects.len().min(abi::MAX_RECTS)].copy_from_slice(&rects[..rects.len().min(abi::MAX_RECTS)]);
        self.ioctl(abi::IOC_SUBMIT, &s)
    }

    fn wait_idle(&self, ms: u32) -> io::Result<()> {
        self.ioctl(abi::IOC_WAIT_IDLE, &ms).map(drop)
    }

    fn stats(&self) -> io::Result<DriverStats> {
        let mut s = DriverStats::default();
        self.ioctl(abi::IOC_STATS, &mut s as *mut DriverStats as *const DriverStats)?;
        Ok(s)
    }

    fn fill(&mut self, r: Rect, v: u8) {
        let Some(r) = r.clip() else { return };
        for y in r.y as usize..(r.y + r.h) as usize {
            self.shadow[y * FB_STRIDE + r.x as usize..y * FB_STRIDE + (r.x + r.w) as usize].fill(v);
        }
    }

    fn restore(&mut self, page: &[u8], r: Rect) {
        let Some(r) = r.clip() else { return };
        for y in r.y as usize..(r.y + r.h) as usize {
            let row = y * FB_STRIDE + r.x as usize..y * FB_STRIDE + (r.x + r.w) as usize;
            self.shadow[row.clone()].copy_from_slice(&page[row]);
        }
    }
}

impl Drop for Driver {
    fn drop(&mut self) {
        // SAFETY: unmaps exactly the mapping made in open(); the slice is not used after.
        unsafe { libc::munmap(self.shadow.as_mut_ptr().cast(), FB_BYTES) };
    }
}

/// What the panel shows: KOReader's framebuffer (the stock driver drew it).
fn read_fb() -> io::Result<Vec<u8>> {
    let mut page = vec![0; FB_BYTES];
    File::open("/dev/fb0")?.read_exact(&mut page)?;
    Ok(page)
}

fn stock_flash() -> io::Result<()> {
    let ok = Command::new("/mnt/us/koreader/fbink").args(["-q", "-s", "-f", "-W", "GC16", "-w"]).status()?.success();
    if ok { Ok(()) } else { Err(io::Error::other("fbink GC16 failed")) }
}

fn print_stats(s: &DriverStats, elapsed: Duration) {
    let e = &s.engine;
    let avg = |sum: u32, n: u32| if n > 0 { f64::from(sum) / f64::from(n) } else { 0.0 };
    println!(
        "frames {} ({:.2} ms each, {} missed), underruns {}, {:.1} s",
        s.frames, f64::from(s.frame_us) / 1000.0, s.missed_frames, s.underruns, elapsed.as_secs_f64()
    );
    println!(
        "LUTs started {} (active {}, starve {}), px started {} parked {} retargeted {}",
        e.luts_started, e.active_luts, e.lut_starve, e.px_started, e.px_parked, e.px_retargeted
    );
    println!(
        "tick avg {:.0} us max {} us; ingest avg {:.0} us max {} us; submit->start latency avg {:.0} us max {} us ({} samples)",
        avg(s.tick_us_sum, e.ticks), s.tick_us_max, avg(s.ingest_us_sum, s.ingests), s.ingest_us_max,
        avg(s.latency_us_sum, s.latencies), s.latency_us_max, s.latencies
    );
    println!("panel {} C, temperature hand-backs {}, hand-backs without the picture {}", s.temp_c, s.temp_handbacks, s.export_skips);
}

/// MXCFB_GET_WORK_BUFFER: _IOWR('F', 0x34, unsigned long); copies the stock WB out.
const MXCFB_GET_WORK_BUFFER: u32 = 3 << 30 | 4 << 16 | (b'F' as u32) << 8 | 0x34;

fn stockwb(points: &[usize]) -> io::Result<()> {
    let fb = OpenOptions::new().read(true).write(true).open("/dev/fb0")?;
    let mut wb = vec![0u16; 800 * 600];
    // SAFETY: the stock ioctl copies its 960 000-byte working buffer to the pointer.
    if unsafe { libc::ioctl(fb.as_raw_fd(), MXCFB_GET_WORK_BUFFER as _, wb.as_mut_ptr()) } < 0 {
        return Err(io::Error::last_os_error());
    }
    let mut hist = [[0u32; 16]; 2];
    let mut luts = [0u32; 64];
    for &e in &wb {
        hist[0][usize::from(e >> 4 & 15)] += 1;
        hist[1][usize::from(e & 15)] += 1;
        luts[usize::from(e >> 10)] += 1;
    }
    for (name, h) in ["NP", "CP"].iter().zip(&hist) {
        let cells: Vec<String> = h.iter().enumerate().filter(|(_, n)| **n > 0).map(|(v, n)| format!("{v:x}:{n}")).collect();
        println!("{name}: {}", cells.join(" "));
    }
    let used: Vec<String> = luts.iter().enumerate().filter(|(_, n)| **n > 0).map(|(v, n)| format!("{v}:{n}")).collect();
    println!("LUT: {}", used.join(" "));
    for &[x, y] in points.as_chunks::<2>().0 {
        let e = wb[panel_index(x, y)];
        println!("fb ({x}, {y}): {e:#06x} = LUT {} PTS {} NP {:x} CP {:x}", e >> 10, e >> 8 & 3, e >> 4 & 15, e & 15);
    }
    Ok(())
}

/// Fills fb rect (x, y, w, h) with gray `ink` through the driver, waits for
/// it to settle and releases: the panel keeps it, fb0 doesn't (hand-back test).
fn draw(r: Rect, ink: u8) -> io::Result<()> {
    let mut d = Driver::open()?;
    let page = read_fb()?;
    d.shadow.copy_from_slice(&page);
    d.acquire()?;
    d.fill(r, ink);
    d.submit(&[r])?;
    d.wait_idle(3000)?;
    d.release()?;
    print_stats(&d.stats()?, Duration::ZERO);
    Ok(())
}

/// Draws what fb0 holds in rect `r` through the driver (the shadow starts as
/// fb0 too, so only `r` is submitted), waits for it and releases.
fn show(r: Rect) -> io::Result<()> {
    let d = Driver::open()?;
    let page = read_fb()?;
    d.shadow.copy_from_slice(&page);
    d.acquire()?;
    d.submit(&[r])?;
    d.wait_idle(3000)?;
    d.release()?;
    print_stats(&d.stats()?, Duration::ZERO);
    Ok(())
}

const SQ: u32 = 120;

/// Bounces a square of gray `ink` over the current page, then restores it.
fn demo(secs: u64, ink: u8) -> io::Result<()> {
    let mut d = Driver::open()?;
    let page = read_fb()?;
    d.shadow.copy_from_slice(&page);
    d.acquire()?;
    let t0 = Instant::now();
    let (mut x, mut y, mut dx, mut dy) = (40i32, 60i32, 9i32, 7i32);
    let (xmax, ymax) = ((FB_W as u32 - SQ) as i32, (FB_H as u32 - SQ) as i32);
    // INKCTL_PERIOD_MS: time between app frames (default 33; 7 starts a LUT every panel frame).
    let period = Duration::from_millis(std::env::var("INKCTL_PERIOD_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(33));
    let mut frames = 0u32;
    while t0.elapsed() < Duration::from_secs(secs) {
        let old = Rect { x: x as u32, y: y as u32, w: SQ, h: SQ };
        d.restore(&page, old);
        (x, y) = (x + dx, y + dy);
        if !(0..=xmax).contains(&x) { dx = -dx; x = x.clamp(0, xmax); }
        if !(0..=ymax).contains(&y) { dy = -dy; y = y.clamp(0, ymax); }
        let new = Rect { x: x as u32, y: y as u32, w: SQ, h: SQ };
        d.fill(new, ink);
        d.submit(&[old, new])?;
        frames += 1;
        std::thread::sleep(period);
    }
    let last = Rect { x: x as u32, y: y as u32, w: SQ, h: SQ };
    d.restore(&page, last);
    d.submit(&[last])?;
    d.wait_idle(3000)?;
    print_stats(&d.stats()?, t0.elapsed());
    println!("{frames} app frames submitted");
    d.release()
}

/// The stock WB's NP (4-bit gray) at fb pixel (x, y).
fn stock_np(x: usize, y: usize) -> io::Result<u16> {
    let fb = OpenOptions::new().read(true).write(true).open("/dev/fb0")?;
    let mut wb = vec![0u16; 800 * 600];
    // SAFETY: the stock ioctl copies its 960 000-byte working buffer to the pointer.
    if unsafe { libc::ioctl(fb.as_raw_fd(), MXCFB_GET_WORK_BUFFER as _, wb.as_mut_ptr()) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(wb[panel_index(x, y)] >> 4 & 15)
}

fn stock_du(r: Rect) -> io::Result<()> {
    let region = format!("top={},left={},width={},height={}", r.y, r.x, r.w, r.h);
    let ok = Command::new("/mnt/us/koreader/fbink").args(["-q", "-s", &region, "-W", "DU", "-w"]).status()?.success();
    if ok { Ok(()) } else { Err(io::Error::other("fbink DU failed")) }
}

/// Hand-back cycles: the driver draws a square and releases with it on the
/// panel; the stock WB must record it, and a stock DU over it (fb0 unchanged,
/// so the page) must erase it. A stock GC16 flash every 10 cycles.
fn cycles(n: u32) -> io::Result<()> {
    let t0 = Instant::now();
    for i in 0..n {
        let r = Rect { x: (i * 37) % (FB_W as u32 - SQ), y: (i * 53) % (FB_H as u32 - SQ), w: SQ, h: SQ };
        let (cx, cy) = ((r.x + SQ / 2) as usize, (r.y + SQ / 2) as usize);
        let page = read_fb()?;
        let s = {
            let mut d = Driver::open()?;
            d.shadow.copy_from_slice(&page);
            d.acquire()?;
            d.fill(r, 0);
            d.submit(&[r])?;
            d.wait_idle(3000)?;
            d.release()?;
            d.stats()?
        };
        if s.underruns > 0 || s.engine.active_luts > 0 || s.export_skips > 0 {
            print_stats(&s, t0.elapsed());
            return Err(io::Error::other(format!("cycle {i}: driver not clean")));
        }
        let handed = stock_np(cx, cy)?;
        stock_du(r)?;
        let after = stock_np(cx, cy)?;
        if handed != 0 || after != 15 {
            return Err(io::Error::other(format!("cycle {i}: stock WB at the square {handed:x} after hand-back, {after:x} after the stock DU (want 0, f)")));
        }
        if i % 10 == 9 {
            stock_flash()?;
            println!("cycle {}: ok, stock GC16 flash ok", i + 1);
        }
    }
    println!("{n} cycles in {:.1} s", t0.elapsed().as_secs_f64());
    Ok(())
}

/// Full-screen flips: the worst case for ingest and commit.
fn bench(n: u32) -> io::Result<()> {
    let mut d = Driver::open()?;
    let page = read_fb()?;
    d.shadow.copy_from_slice(&page);
    d.acquire()?;
    let t0 = Instant::now();
    for i in 0..n {
        d.fill(Rect::FULL, if i % 2 == 0 { 0 } else { 0xFF });
        let t = Instant::now();
        let changed = d.submit(&[Rect::FULL])?;
        let submit = t.elapsed();
        d.wait_idle(3000)?;
        println!("flip {}: {changed} px changed, submit {} us, settled after {} ms", i + 1, submit.as_micros(), t.elapsed().as_millis());
    }
    d.restore(&page, Rect::FULL);
    d.submit(&[Rect::FULL])?;
    d.wait_idle(3000)?;
    print_stats(&d.stats()?, t0.elapsed());
    d.release()
}

fn main() -> io::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let num = |i: usize, default: u64| args.get(i).and_then(|a| a.parse().ok()).unwrap_or(default);
    match args.get(1).map(String::as_str) {
        Some("demo") => demo(num(2, 10), num(3, 0).min(255) as u8),
        Some("cycles") => cycles(num(2, 10) as u32),
        Some("bench") => bench(num(2, 4) as u32),
        Some("selfbench") => {
            selfbench::selfbench(num(2, 8) as usize);
            Ok(())
        }
        Some("draw") => {
            let v = |i| num(i, 0) as u32;
            draw(Rect { x: v(2), y: v(3), w: v(4), h: v(5) }, v(6).min(255) as u8)
        }
        Some("show") => {
            let v = |i, d| num(i, d) as u32;
            show(Rect { x: v(2, 0), y: v(3, 0), w: v(4, FB_W as u64), h: v(5, FB_H as u64) })
        }
        Some("stockwb") => stockwb(&args[2..].iter().filter_map(|a| a.parse().ok()).collect::<Vec<usize>>()),
        Some("stats") => Driver::open().and_then(|d| d.stats()).map(|s| print_stats(&s, Duration::ZERO)),
        _ => {
            eprintln!("usage: inkctl demo [SECONDS [INK]] | cycles N | bench [FLIPS] | stats | selfbench [ROUNDS] | draw X Y W H INK | show [X Y W H] | stockwb [X Y]..");
            std::process::exit(2);
        }
    }
}
