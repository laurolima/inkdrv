//! A fixed-size set of panel tiles.

use crate::geom::TILES;

const WORDS: usize = TILES.div_ceil(32);

#[derive(Clone)]
pub struct TileSet([u32; WORDS]);

impl Default for TileSet {
    fn default() -> Self {
        TileSet([0; WORDS])
    }
}

impl TileSet {
    pub fn insert(&mut self, t: usize) {
        if let Some(w) = self.0.get_mut(t / 32) {
            *w |= 1 << (t % 32);
        }
    }

    pub fn remove(&mut self, t: usize) {
        if let Some(w) = self.0.get_mut(t / 32) {
            *w &= !(1 << (t % 32));
        }
    }

    pub fn is_empty(&self) -> bool {
        self.0.iter().all(|&w| w == 0)
    }

    pub fn clear(&mut self) {
        self.0 = [0; WORDS];
    }

    /// The smallest member >= `from`. Index-based, so callers may change the
    /// set between calls without copying it (kernel stack budget).
    pub fn next_from(&self, from: usize) -> Option<usize> {
        let mut i = from / 32;
        let mut w = self.0.get(i)? & (!0u32 << (from % 32));
        loop {
            if w != 0 {
                return Some(i * 32 + w.trailing_zeros() as usize);
            }
            i += 1;
            w = *self.0.get(i)?;
        }
    }

    /// Members in ascending order.
    pub fn iter(&self) -> impl Iterator<Item = usize> + '_ {
        let mut next = 0;
        core::iter::from_fn(move || {
            let t = self.next_from(next)?;
            next = t + 1;
            Some(t)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn set_ops() {
        let mut s = TileSet::default();
        for t in [0, 31, 32, 1000, TILES - 1] {
            s.insert(t);
        }
        s.remove(31);
        assert_eq!(s.iter().collect::<Vec<_>>(), vec![0, 32, 1000, TILES - 1]);
        s.clear();
        assert!(s.is_empty());
    }
}
