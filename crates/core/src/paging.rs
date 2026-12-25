//! x86-64 page tables, of four levels or five.

use crate::mem::Memory;
use crate::{Error, Result};

const PRESENT: u64 = 1;
const LARGE: u64 = 1 << 7;
const ADDRESS: u64 = 0x000f_ffff_ffff_f000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Levels {
    Four,
    Five,
}

impl Levels {
    pub fn count(self) -> u32 {
        match self {
            Self::Four => 4,
            Self::Five => 5,
        }
    }

    /// Whether the address is one the processor would take.
    pub fn canonical(self, va: u64) -> bool {
        let unused = 64 - (12 + 9 * self.count());
        ((va << unused) as i64 >> unused) as u64 == va
    }
}

/// Where `va` lies in guest-physical memory under the tables at `root`.
pub fn translate(memory: &Memory, root: u64, levels: Levels, va: u64) -> Result<u64> {
    if !levels.canonical(va) {
        return Err(Error::NotMapped { va });
    }
    let mut table = root & ADDRESS;
    for level in (0..levels.count()).rev() {
        let shift = 12 + 9 * level;
        let entry = memory.u64(table + ((va >> shift) & 0x1ff) * 8)?;
        if entry & PRESENT == 0 {
            return Err(Error::NotMapped { va });
        }
        let within = (1u64 << shift) - 1;
        // Bit 7 is the size bit only at the 1 GiB and 2 MiB levels.
        if level == 0 || (entry & LARGE != 0 && (level == 1 || level == 2)) {
            return Ok((entry & ADDRESS & !within) | (va & within));
        }
        if entry & LARGE != 0 {
            return Err(Error::Invalid(format!("a page table entry for {va:#x} has a reserved bit set")));
        }
        table = entry & ADDRESS;
    }
    unreachable!("the last level answers")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mem::Flat;
    use std::io::Cursor;

    fn memory(entries: &[(u64, u64)]) -> Memory {
        let mut bytes = vec![0; 8 * 4096];
        for (at, entry) in entries {
            bytes[*at as usize..*at as usize + 8].copy_from_slice(&entry.to_le_bytes());
        }
        Memory::new(Box::new(Flat::new(Cursor::new(bytes)).unwrap()), 100)
    }

    const VA: u64 = 0xffff_8880_0000_0000 | (3 << 30) | (5 << 21) | (7 << 12) | 0x123;

    #[test]
    fn four_levels_and_each_size() {
        let top = ((VA >> 39) & 0x1ff) * 8;
        let no_execute = 1 << 63;
        let small = memory(&[(top, 0x1003), (0x1000 + 24, 0x2003), (0x2000 + 40, 0x3003), (0x3000 + 56, 0x9000 | no_execute | 3)]);
        assert_eq!(translate(&small, 0, Levels::Four, VA), Ok(0x9123));
        let two_mib = memory(&[(top, 0x1003), (0x1000 + 24, 0x2003), (0x2000 + 40, 0x4000_0083 | (1 << 12))]);
        assert_eq!(translate(&two_mib, 0, Levels::Four, VA), Ok(0x4000_0000 | (7 << 12) | 0x123));
        let one_gib = memory(&[(top, 0x1003), (0x1000 + 24, 0x8000_0083)]);
        assert_eq!(translate(&one_gib, 0, Levels::Four, VA), Ok(0x8000_0000 | (5 << 21) | (7 << 12) | 0x123));
    }

    #[test]
    fn five_levels() {
        let va = 0xff11_0000_0000_0000 | (VA & 0xffff_ffff);
        let tables = memory(&[(((va >> 48) & 0x1ff) * 8, 0x1003), (0x1000, 0x2003), (0x2000 + 24, 0x8000_0083)]);
        assert_eq!(translate(&tables, 0, Levels::Five, va), Ok(0x8000_0000 | (5 << 21) | (7 << 12) | 0x123));
        assert_eq!(translate(&tables, 0, Levels::Four, va), Err(Error::NotMapped { va }));
    }

    #[test]
    fn what_is_not_there_is_said() {
        assert_eq!(translate(&memory(&[]), 0, Levels::Four, VA), Err(Error::NotMapped { va: VA }));
        let outside = memory(&[(((VA >> 39) & 0x1ff) * 8, 0x7000_0003)]);
        assert!(matches!(translate(&outside, 0, Levels::Four, VA), Err(Error::NoMemory { .. })));
        let reserved = memory(&[(((VA >> 39) & 0x1ff) * 8, 0x1083)]);
        assert!(matches!(translate(&reserved, 0, Levels::Four, VA), Err(Error::Invalid(_))));
    }

    /// A table that maps itself must not make the walk go on for ever.
    #[test]
    fn a_table_that_maps_itself_ends() {
        let top = ((VA >> 39) & 0x1ff) * 8;
        let looped = memory(&[(top, 3), (24, 3), (40, 3), (56, 3)]);
        assert!(translate(&looped, 0, Levels::Four, VA).is_ok());
    }
}
