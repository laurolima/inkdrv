//! inkrs: the C-callable surface of inkcore, linked into inkdrv.ko.
//!
//! Every exported symbol starts with `ink_rs_`; build.sh keeps only those
//! global, so the Rust runtime (core, compiler_builtins) stays private.
//! Signatures use fixed-width integers and pointers only (no enums: the
//! kernel's enum ABI differs from this target's). All unsafe code of the
//! driver's Rust side is here: turning C pointers into slices.
#![no_std]

use core::slice;
use inkcore::engine::{Engine, Planes, Stats};
use inkcore::geom::{FB_BYTES, PIXELS, Rect};
use inkcore::gray::Gray8;
use inkcore::seq::{Bw, Library};
use inkcore::wb::Row;
use inkcore::wfm::{self, Code};

/// Both libraries' engines; `import` picks the one that drives until the
/// next hand-back. Their rows don't overlap (gray rows have bit 9 set), so
/// one waveform holds both. All-zero bytes are valid before init.
pub struct Eng {
    bw: Engine<Bw>,
    gray: Engine<Gray8>,
    gray_on: bool,
}

/// Runs `$body` with `$x` bound to the active engine.
macro_rules! active {
    ($e:expr, $x:ident => $body:expr) => {
        if $e.gray_on {
            let $x = &mut $e.gray;
            $body
        } else {
            let $x = &mut $e.bw;
            $body
        }
    };
}

/// The planes as the kernel allocated them (see ink_rs.h).
#[repr(C)]
pub struct InkPlanes {
    pub wb: *mut u16,
    pub wbs: *mut u16,
    pub tgt: *mut u8,
    pub lvl: *mut u8,
    pub dc: *mut i8,
    pub shadow: *const u8,
}

const EINVAL: i32 = 22;
const EBUSY: i32 = 16;

unsafe extern "C" {
    /// Never returns: stops driving, hands the display back, parks the thread.
    fn ink_fatal(line: u32) -> !;
}

#[panic_handler]
fn panic(info: &core::panic::PanicInfo) -> ! {
    let line = info.location().map_or(0, |l| l.line());
    // SAFETY: ink_fatal is provided by the C shim and never returns.
    unsafe { ink_fatal(line) }
}

/// SAFETY: `p` points at valid planes of PIXELS (wb, wbs, tgt) and FB_BYTES
/// (shadow) elements, not aliased elsewhere for the call's duration.
unsafe fn planes<'a>(p: *const InkPlanes) -> Option<(Planes<'a>, &'a [u8])> {
    // SAFETY: guaranteed by the caller.
    let p = unsafe { p.as_ref()? };
    if p.wb.is_null() || p.wbs.is_null() || p.tgt.is_null() || p.lvl.is_null() || p.dc.is_null() || p.shadow.is_null() {
        return None;
    }
    // SAFETY: non-null, sized and exclusive per the caller's contract.
    unsafe {
        Some((
            Planes {
                wb: slice::from_raw_parts_mut(p.wb, PIXELS),
                wbs: slice::from_raw_parts_mut(p.wbs, PIXELS),
                tgt: slice::from_raw_parts_mut(p.tgt, PIXELS),
                lvl: slice::from_raw_parts_mut(p.lvl, PIXELS),
                dc: slice::from_raw_parts_mut(p.dc, PIXELS),
            },
            slice::from_raw_parts(p.shadow, FB_BYTES),
        ))
    }
}

/// SAFETY: `e` is null or points at an engine set up by ink_rs_engine_init.
unsafe fn engine<'a>(e: *mut Eng) -> Option<&'a mut Eng> {
    // SAFETY: guaranteed by the caller.
    unsafe { e.as_mut() }
}

#[unsafe(no_mangle)]
pub extern "C" fn ink_rs_abi_version() -> u32 {
    inkcore::ABI_VERSION
}

#[unsafe(no_mangle)]
pub extern "C" fn ink_rs_engine_size() -> u32 {
    size_of::<Eng>() as u32
}

#[unsafe(no_mangle)]
pub extern "C" fn ink_rs_engine_align() -> u32 {
    align_of::<Eng>() as u32
}

/// `e`: ink_rs_engine_size() zeroed bytes (all-zero is a valid Engine);
/// initialised in place, so no large temporary lands on the kernel stack.
/// `black`/`white`: full push lengths in frames.
///
/// # Safety
/// `e` must be such a buffer, suitably aligned and exclusively owned.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ink_rs_engine_init(e: *mut Eng, lut_cap: u32, black: u32, white: u32) -> i32 {
    // SAFETY: see the function contract.
    let Some(e) = (unsafe { engine(e) }) else { return -EINVAL };
    let max = inkcore::seq::MAX_PUSH as u32;
    e.bw.lib_mut().init(black.min(max) as u8, white.min(max) as u8);
    e.bw.init(lut_cap.min(62) as u8);
    e.gray.lib_mut().init();
    e.gray.init(lut_cap.min(62) as u8);
    e.gray_on = false;
    0
}

/// Writes the waveform of both libraries (each row from the library that owns
/// it); returns its length or a negative errno.
///
/// # Safety
/// `e` from ink_rs_engine_init; `buf` valid for `len` writable bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ink_rs_waveform(e: *mut Eng, buf: *mut u8, len: u32) -> i32 {
    // SAFETY: see the function contract.
    let Some(e) = (unsafe { engine(e) }) else { return -EINVAL };
    if buf.is_null() {
        return -EINVAL;
    }
    // SAFETY: see the function contract.
    let buf = unsafe { slice::from_raw_parts_mut(buf, len as usize) };
    let (bw, gray) = (e.bw.lib(), e.gray.lib());
    let code = |r: Row, f: usize| -> Code { if r.get() & 0x200 != 0 { gray.code(r, f) } else { bw.code(r, f) } };
    wfm::build(buf, bw.frames().max(gray.frames()), code).map_or(-EINVAL, |n| n as i32)
}

/// Takes the panel over with the black-and-white or the gray engine (`gray`),
/// from the stock working buffer `stock` (PIXELS entries, what the panel
/// shows), or, if `stock` is null, from the shadow.
///
/// # Safety
/// `e` from ink_rs_engine_init; `p` as for `planes`; `stock` null or PIXELS readable u16.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ink_rs_import(e: *mut Eng, p: *const InkPlanes, invert: u32, stock: *const u16, gray: u32) -> i32 {
    // SAFETY: see the function contract.
    let (Some(e), Some((mut p, shadow))) = (unsafe { (engine(e), planes(p)) }) else { return -EINVAL };
    e.gray_on = gray != 0;
    if stock.is_null() {
        active!(e, x => x.import(&mut p, shadow, invert != 0));
    } else {
        // SAFETY: non-null and PIXELS long per the contract.
        let stock = unsafe { slice::from_raw_parts(stock, PIXELS) };
        active!(e, x => x.import_stock(&mut p, stock));
    }
    0
}

/// Writes the panel state into the stock working buffer `stock`; -EBUSY
/// unless quiescent (a push in flight has no settled tone yet).
///
/// # Safety
/// `e` from ink_rs_engine_init; `p` as for `planes`; `stock` PIXELS writable u16.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ink_rs_export(e: *mut Eng, p: *const InkPlanes, stock: *mut u16) -> i32 {
    // SAFETY: see the function contract.
    let (Some(e), Some((p, _))) = (unsafe { (engine(e), planes(p)) }) else { return -EINVAL };
    if stock.is_null() {
        return -EINVAL;
    }
    if !active!(e, x => x.quiescent()) {
        return -EBUSY;
    }
    // SAFETY: non-null and PIXELS long per the contract.
    let stock = unsafe { slice::from_raw_parts_mut(stock, PIXELS) };
    active!(e, x => x.export_stock(&p, stock));
    0
}

/// Returns the number of targets that changed.
///
/// # Safety
/// `e` from ink_rs_engine_init; `p` as for `planes`; `r` readable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ink_rs_ingest(e: *mut Eng, p: *const InkPlanes, r: *const Rect, invert: u32) -> i32 {
    // SAFETY: see the function contract.
    match unsafe { (engine(e), planes(p), r.as_ref()) } {
        (Some(e), Some((mut p, shadow)), Some(r)) => active!(e, x => x.ingest(&mut p, shadow, *r, invert != 0)) as i32,
        _ => -EINVAL,
    }
}

/// Returns the LUT to start (1..=62), 0 for none, or a negative errno.
///
/// # Safety
/// `e` from ink_rs_engine_init; `p` as for `planes`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ink_rs_tick(
    e: *mut Eng,
    p: *const InkPlanes,
    done_lo: u32,
    done_hi: u32,
    frame: u32,
    commit: u32,
) -> i32 {
    // SAFETY: see the function contract.
    match unsafe { (engine(e), planes(p)) } {
        (Some(e), Some((mut p, _))) => {
            let done = u64::from(done_hi) << 32 | u64::from(done_lo);
            active!(e, x => x.tick(&mut p, done, frame, commit != 0)).map_or(0, |l| i32::from(l.get()))
        }
        _ => -EINVAL,
    }
}

/// At most `cap` pixel starts per LUT, both engines (0: no cap).
///
/// # Safety
/// `e` from ink_rs_engine_init.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ink_rs_set_start_cap(e: *mut Eng, cap: u32) {
    // SAFETY: see the function contract.
    if let Some(e) = unsafe { engine(e) } {
        e.bw.set_start_cap(cap);
        e.gray.set_start_cap(cap);
    }
}

/// 1 when nothing is left to drive and no LUT runs.
///
/// # Safety
/// `e` from ink_rs_engine_init.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ink_rs_idle(e: *mut Eng) -> i32 {
    // SAFETY: see the function contract.
    unsafe { engine(e) }.is_some_and(|e| active!(e, x => x.idle())) as i32
}

/// 1 when no LUT runs or waits to be parked.
///
/// # Safety
/// `e` from ink_rs_engine_init.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ink_rs_quiescent(e: *mut Eng) -> i32 {
    // SAFETY: see the function contract.
    unsafe { engine(e) }.is_some_and(|e| active!(e, x => x.quiescent())) as i32
}

/// # Safety
/// `e` from ink_rs_engine_init; `out` writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ink_rs_stats(e: *mut Eng, out: *mut Stats) {
    // SAFETY: see the function contract.
    if let (Some(e), Some(out)) = unsafe { (engine(e), out.as_mut()) } {
        *out = active!(e, x => x.stats());
    }
}
