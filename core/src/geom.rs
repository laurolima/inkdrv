//! Framebuffer and panel geometry.
//!
//! KOReader draws a 600x800 portrait framebuffer (stride 608, rotate 3). The
//! panel and the working buffer are 800x600 landscape. Measured mapping
//! (hw-facts P2/P16): fb (px, py) -> panel (x = py, y = 599 - px).

pub const PANEL_W: usize = 800;
pub const PANEL_H: usize = 600;
pub const PIXELS: usize = PANEL_W * PANEL_H;
pub const FB_W: usize = 600;
pub const FB_H: usize = 800;
pub const FB_STRIDE: usize = 608;
pub const FB_BYTES: usize = FB_STRIDE * FB_H;

pub const TILE: usize = 16;
pub const TILES_X: usize = PANEL_W / TILE;
pub const TILES_Y: usize = PANEL_H.div_ceil(TILE);
pub const TILES: usize = TILES_X * TILES_Y;

/// A rectangle in framebuffer coordinates.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(C)]
pub struct Rect {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

impl Rect {
    pub const FULL: Rect = Rect { x: 0, y: 0, w: FB_W as u32, h: FB_H as u32 };

    /// The part of `self` inside the framebuffer, or None if empty.
    pub fn clip(self) -> Option<Rect> {
        let (x0, y0) = (self.x.min(FB_W as u32), self.y.min(FB_H as u32));
        let x1 = self.x.saturating_add(self.w).min(FB_W as u32);
        let y1 = self.y.saturating_add(self.h).min(FB_H as u32);
        (x1 > x0 && y1 > y0).then_some(Rect { x: x0, y: y0, w: x1 - x0, h: y1 - y0 })
    }
}

/// Panel pixel index of framebuffer pixel (px, py). Callers pass clipped coordinates.
pub const fn panel_index(px: usize, py: usize) -> usize {
    (PANEL_H - 1 - px) * PANEL_W + py
}

/// Tile number of a panel pixel index.
pub const fn tile_of(i: usize) -> usize {
    (i / PANEL_W / TILE) * TILES_X + (i % PANEL_W) / TILE
}

/// Panel pixel indices of one tile, row by row.
pub fn tile_rows(t: usize) -> impl Iterator<Item = core::ops::Range<usize>> {
    let (tx, ty) = (t % TILES_X, t / TILES_X);
    let y0 = ty * TILE;
    (y0..(y0 + TILE).min(PANEL_H)).map(move |y| {
        let x0 = y * PANEL_W + tx * TILE;
        x0..x0 + TILE
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mapping_matches_measured_corner() {
        // fbink's 64x64 top-left refresh landed at panel x 0..63, y 536..599.
        assert_eq!(panel_index(0, 0), 599 * PANEL_W);
        assert_eq!(panel_index(63, 63), 536 * PANEL_W + 63);
        assert_eq!(panel_index(FB_W - 1, FB_H - 1), PANEL_W - 1);
    }

    #[test]
    fn tiles_cover_panel_once() {
        let mut seen = [0u8; PIXELS];
        for t in 0..TILES {
            for r in tile_rows(t) {
                for i in r {
                    seen[i] += 1;
                    assert_eq!(tile_of(i), t);
                }
            }
        }
        assert!(seen.iter().all(|&n| n == 1));
    }

    #[test]
    fn clip() {
        assert_eq!(Rect { x: 590, y: 790, w: 50, h: 50 }.clip(), Some(Rect { x: 590, y: 790, w: 10, h: 10 }));
        assert_eq!(Rect { x: 600, y: 0, w: 5, h: 5 }.clip(), None);
    }
}
