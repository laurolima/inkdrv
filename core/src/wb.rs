//! Working-buffer entries: what the EPDC reads for each pixel on every frame.
//!
//! Layout (to be confirmed by probe P6): bits [9:0] pick the waveform row,
//! bits [15:10] the LUT whose frame counter plays it.

/// A LUT number. 0 is reserved by the stock driver; `PARK` is never started.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Lut(u8);

/// A waveform row, `(ext << 8) | (new << 4) | old` in stock terms.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Row(u16);

/// One packed working-buffer entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(transparent)]
pub struct Entry(pub u16);

impl Lut {
    pub const PARK: Lut = Lut(63);
    pub const FIRST: u8 = 1;
    pub const LAST: u8 = 62;

    pub const fn new(n: u8) -> Option<Lut> {
        if n >= Self::FIRST && n <= Self::LAST { Some(Lut(n)) } else { None }
    }

    pub const fn get(self) -> u8 {
        self.0
    }
}

impl Row {
    pub const HOLD: Row = Row(0);
    pub const COUNT: u16 = 1024;

    pub const fn new(r: u16) -> Option<Row> {
        if r < Self::COUNT { Some(Row(r)) } else { None }
    }

    pub const fn get(self) -> u16 {
        self.0
    }
}

impl Entry {
    pub const fn new(lut: Lut, row: Row) -> Entry {
        Entry(((lut.0 as u16) << 10) | row.0)
    }

    pub const fn lut(self) -> Lut {
        Lut((self.0 >> 10) as u8)
    }

    pub const fn row(self) -> Row {
        Row(self.0 & 0x3FF)
    }

    pub const fn parked(self) -> Entry {
        Entry::new(Lut::PARK, self.row())
    }

    pub const fn is_parked(self) -> bool {
        self.lut().0 == Lut::PARK.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        for l in Lut::FIRST..=Lut::LAST {
            for r in [0, 1, 511, 1023] {
                let (lut, row) = (Lut::new(l).unwrap(), Row::new(r).unwrap());
                let e = Entry::new(lut, row);
                assert_eq!((e.lut(), e.row()), (lut, row));
                assert!(e.parked().is_parked() && e.parked().row() == row);
            }
        }
    }

    #[test]
    fn bounds() {
        assert!(Lut::new(0).is_none() && Lut::new(63).is_none());
        assert!(Row::new(1024).is_none());
    }
}
