//! The EPDC's LUTs, used as a ring of frame clocks.
//!
//! Each tick that has pixels to start reserves one free LUT, tags those pixels
//! with it, and starts it. A completed LUT drains: its pixels are parked
//! (hw-facts P3: a reused LUT number replays every pixel still tagged with it)
//! and only then does it become free again.
//!
//! All-zero memory is a valid, empty `Luts` (the kernel allocates it zeroed).

use crate::tiles::TileSet;
use crate::wb::Lut;

const SLOTS: usize = 64;

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum State {
    #[default]
    Free = 0,
    Active,
    Draining,
}

#[derive(Default)]
struct Slot {
    state: State,
    /// Frame count when the LUT was started; it runs from the next frame (P4).
    start: u32,
    owned: TileSet,
}

pub struct Luts {
    slots: [Slot; SLOTS],
    cap: u8,
    cursor: u8,
}

impl Luts {
    /// Uses LUTs 1..=cap (cap is clamped to the hardware's 62).
    pub fn init(&mut self, cap: u8) {
        self.cap = cap.clamp(Lut::FIRST, Lut::LAST);
        self.cursor = Lut::FIRST;
        self.slots.iter_mut().for_each(|s| *s = Slot::default());
    }

    /// The next free LUT after the last one started (round robin), if any.
    pub fn reserve(&self) -> Option<Lut> {
        let mut l = self.cursor;
        for _ in Lut::FIRST..=self.cap {
            if self.state(l) == State::Free {
                return Lut::new(l);
            }
            l = if l >= self.cap { Lut::FIRST } else { l + 1 };
        }
        None
    }

    pub fn own(&mut self, lut: Lut, tile: usize) {
        if let Some(s) = self.slot(lut) {
            s.owned.insert(tile);
        }
    }

    pub fn start(&mut self, lut: Lut, frame: u32) {
        if let Some(s) = self.slot(lut) {
            s.state = State::Active;
            s.start = frame;
        }
        self.cursor = if lut.get() >= self.cap { Lut::FIRST } else { lut.get() + 1 };
    }

    pub fn complete(&mut self, lut: Lut) {
        if let Some(s) = self.slot(lut).filter(|s| s.state == State::Active) {
            s.state = State::Draining;
        }
    }

    /// A LUT that completed and still needs its pixels parked.
    pub fn draining(&self) -> Option<Lut> {
        let n = self.slots.iter().position(|s| s.state == State::Draining)?;
        Lut::new(n as u8)
    }

    /// Tiles holding pixels tagged with `lut`.
    pub fn owned(&self, lut: Lut) -> Option<&TileSet> {
        self.slots.get(lut.get() as usize).map(|s| &s.owned)
    }

    /// Marks a drained LUT free; call once its pixels are parked.
    pub fn free(&mut self, lut: Lut) {
        if let Some(s) = self.slot(lut) {
            s.owned.clear();
            s.state = State::Free;
        }
    }

    /// Frames `lut` has delivered by tick `now` (ticks are frame counts).
    /// The driver ticks late in each frame: a LUT started then runs from the
    /// very next boundary (hw-facts P4), and by the next late tick the frame
    /// in progress is nearly all scanned, so it counts as delivered.
    pub fn delivered(&self, lut: Lut, now: u32) -> u32 {
        self.slots.get(lut.get() as usize).map_or(0, |s| now.wrapping_sub(s.start))
    }

    pub fn state(&self, lut: u8) -> State {
        self.slots.get(lut as usize).map_or(State::Free, |s| s.state)
    }

    /// No LUT running or waiting to be parked.
    pub fn quiescent(&self) -> bool {
        self.slots.iter().all(|s| s.state == State::Free)
    }

    pub fn active_count(&self) -> usize {
        self.slots.iter().filter(|s| s.state == State::Active).count()
    }

    fn slot(&mut self, lut: Lut) -> Option<&mut Slot> {
        self.slots.get_mut(lut.get() as usize)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn luts(cap: u8) -> Box<Luts> {
        // SAFETY: all-zero bytes are a valid Luts (documented invariant under test here).
        let mut l: Box<Luts> = unsafe { Box::new_zeroed().assume_init() };
        l.init(cap);
        l
    }

    #[test]
    fn round_robin_and_drain() {
        let mut l = luts(3);
        let a = l.reserve().unwrap();
        assert_eq!(a.get(), 1);
        l.own(a, 7);
        l.start(a, 0);
        let b = l.reserve().unwrap();
        assert_eq!(b.get(), 2);
        l.start(b, 0);
        assert_eq!(l.reserve().unwrap().get(), 3);
        l.start(Lut::new(3).unwrap(), 0);
        assert!(l.reserve().is_none());
        l.complete(a);
        let d = l.draining().unwrap();
        assert_eq!((d, l.owned(d).unwrap().iter().collect::<Vec<_>>()), (a, vec![7]));
        l.free(d);
        assert_eq!(l.reserve(), Some(a));
        assert!(!l.quiescent());
    }

    #[test]
    fn completion_of_unstarted_lut_is_ignored() {
        let mut l = luts(4);
        l.complete(Lut::new(2).unwrap());
        assert!(l.draining().is_none() && l.quiescent());
    }
}
