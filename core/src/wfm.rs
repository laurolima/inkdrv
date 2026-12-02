//! EPDC waveform blobs (the data the EPDC reads through EPDC_WVADDR).
//!
//! Layout, offsets relative to the blob start (hw-facts P16):
//!   u64 mode_table[MODES]  -> offset of that mode's temperature table
//!   u64 temp_table[TEMPS]  -> offset of the phase block (all bands share it for now)
//!   phase block: u64 nframes, then nframes frames of 512 bytes
//! A frame holds 1024 4-bit codes indexed by row; byte = row / 2, low nibble
//! for even rows.

use crate::wb::Row;

pub const FRAME_BYTES: usize = 512;
pub const TEMPS: usize = 15;

/// What a pixel's row does in one frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Code {
    Hold = 0,
    Black = 1,
    White = 2,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    TooSmall,
    NoFrames,
    /// The last frame must hold everywhere: an undriven tail stops charge lingering.
    DrivingTail,
}

/// Bytes a one-mode blob of `frames` frames needs.
pub const fn size(frames: usize) -> usize {
    8 + 8 * TEMPS + 8 + frames * FRAME_BYTES
}

/// Writes a one-mode blob; `code(row, frame)` gives every entry.
pub fn build(buf: &mut [u8], frames: usize, code: impl Fn(Row, usize) -> Code) -> Result<usize, Error> {
    if frames == 0 {
        return Err(Error::NoFrames);
    }
    let len = size(frames);
    let out = buf.get_mut(..len).ok_or(Error::TooSmall)?;
    out.fill(0);
    let temp_table = 8u64;
    let phase = temp_table + 8 * TEMPS as u64;
    put_u64(out, 0, temp_table);
    for t in 0..TEMPS {
        put_u64(out, 8 + 8 * t, phase);
    }
    put_u64(out, phase as usize, frames as u64);
    let body = out.get_mut(phase as usize + 8..).ok_or(Error::TooSmall)?;
    for (f, frame) in body.as_chunks_mut::<FRAME_BYTES>().0.iter_mut().enumerate() {
        for (pair, byte) in frame.iter_mut().enumerate() {
            let lo = row_code(&code, 2 * pair, f);
            let hi = row_code(&code, 2 * pair + 1, f);
            if f + 1 == frames && (lo | hi) != 0 {
                return Err(Error::DrivingTail);
            }
            *byte = lo | hi << 4;
        }
    }
    Ok(len)
}

fn row_code(code: &impl Fn(Row, usize) -> Code, r: usize, frame: usize) -> u8 {
    Row::new(r as u16).map_or(0, |row| code(row, frame) as u8)
}

fn put_u64(buf: &mut [u8], at: usize, v: u64) {
    if let Some(dst) = buf.get_mut(at..at + 8) {
        dst.copy_from_slice(&v.to_le_bytes());
    }
}

/// Reads back one entry (used by the simulator and tests).
pub fn code_at(blob: &[u8], row: Row, frame: usize) -> Option<Code> {
    let phase = u64::from_le_bytes(blob.get(8..16)?.try_into().ok()?) as usize;
    let frames = u64::from_le_bytes(blob.get(phase..phase + 8)?.try_into().ok()?) as usize;
    if frame >= frames {
        return None;
    }
    let r = row.get() as usize;
    let byte = *blob.get(phase + 8 + frame * FRAME_BYTES + r / 2)?;
    match (byte >> (4 * (r % 2))) & 0xF {
        0 => Some(Code::Hold),
        1 => Some(Code::Black),
        2 => Some(Code::White),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pattern(row: Row, f: usize) -> Code {
        match (row.get(), f) {
            (0x00F, 0..=4) => Code::Black,
            (0x0F0, 0..=4) => Code::White,
            _ => Code::Hold,
        }
    }

    #[test]
    fn matches_probe_p16_blob() {
        // probe/mkwfm.py p16.wrf 6 0x00f=bbbbb0 0x0f0=wwwww0, minus its 64-byte file header.
        let mut buf = [0u8; 4096];
        let n = build(&mut buf, 6, pattern).unwrap();
        assert_eq!(n, size(6));
        for f in 0..6 {
            for r in [0u16, 0x00F, 0x0F0, 0x3FF] {
                let row = Row::new(r).unwrap();
                assert_eq!(code_at(&buf, row, f), Some(pattern(row, f)));
            }
        }
        assert_eq!(code_at(&buf, Row::HOLD, 6), None);
    }

    #[test]
    fn rejects_driving_tail_and_small_buffers() {
        let mut buf = [0u8; 4096];
        assert_eq!(build(&mut buf, 1, |_, _| Code::Black), Err(Error::DrivingTail));
        assert_eq!(build(&mut buf[..100], 2, pattern), Err(Error::TooSmall));
    }
}
