//! The /dev/inkdrv interface. Mirrored by kmod/c/ink_abi.h; both sides check
//! the struct sizes (the kernel at load, userspace in tests).

use crate::engine::Stats;
use crate::geom::Rect;

pub const DEVICE: &str = "/dev/inkdrv";
pub const MAX_RECTS: usize = 16;

/// ACQUIRE flags: the framebuffer is inverted (night mode).
pub const FLAG_INVERT: u32 = 1;
/// ACQUIRE flags: drive 8 gray tones instead of black and white.
pub const FLAG_GRAY: u32 = 2;

#[derive(Clone, Copy, Debug, Default)]
#[repr(C)]
pub struct Acquire {
    pub flags: u32,
    /// Framebuffer rotation; only 3 (KOReader on the Basic 3) is supported.
    pub rotate: u32,
}

#[derive(Clone, Copy, Debug, Default)]
#[repr(C)]
pub struct Submit {
    pub n: u32,
    pub flags: u32,
    pub rects: [Rect; MAX_RECTS],
}

#[derive(Clone, Copy, Debug, Default)]
#[repr(C)]
pub struct DriverStats {
    pub engine: Stats,
    pub frames: u32,
    pub missed_frames: u32,
    pub underruns: u32,
    pub tick_us_max: u32,
    pub ingest_us_max: u32,
    pub frame_us: u32,
    pub acquired: u32,
    /// Totals for averages: microseconds and counts.
    pub tick_us_sum: u32,
    pub ingest_us_sum: u32,
    pub ingests: u32,
    /// Submit with changes -> LUT start: max, sum (us) and samples.
    pub latency_us_max: u32,
    pub latency_us_sum: u32,
    pub latencies: u32,
    /// Last panel temperature reading, °C.
    pub temp_c: i32,
    /// Hand-backs because the panel left the temperature window.
    pub temp_handbacks: u32,
    /// Hand-backs that could not write the panel state into the stock WB.
    pub export_skips: u32,
}

const fn ioc(dir: u32, nr: u32, size: usize) -> u32 {
    dir << 30 | (size as u32) << 16 | (b'I' as u32) << 8 | nr
}
const WRITE: u32 = 1;
const READ: u32 = 2;

pub const IOC_ACQUIRE: u32 = ioc(WRITE, 1, size_of::<Acquire>());
pub const IOC_RELEASE: u32 = ioc(0, 2, 0);
pub const IOC_SUBMIT: u32 = ioc(WRITE, 3, size_of::<Submit>());
pub const IOC_WAIT_IDLE: u32 = ioc(WRITE, 4, size_of::<u32>());
pub const IOC_STATS: u32 = ioc(READ, 5, size_of::<DriverStats>());

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_match_c_header() {
        // Values asserted in kmod/c/ink_abi.h.
        assert_eq!(size_of::<Acquire>(), 8);
        assert_eq!(size_of::<Submit>(), 8 + 16 * 16);
        assert_eq!(size_of::<Stats>(), 32);
        assert_eq!(size_of::<DriverStats>(), 32 + 64);
        assert_eq!(IOC_SUBMIT, 0x4108_4903);
    }
}
