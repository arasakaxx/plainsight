//! Guest-physical memory, a page at a time.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::io::{Read, Seek, SeekFrom, Write};
use std::rc::Rc;

use crate::{Error, Result};

pub const PAGE: u64 = 4096;
pub type Page = [u8; PAGE as usize];

/// virtax's x86-64 machines have memory from 0 to 3 GiB, a hole for devices,
/// and the rest from 4 GiB on.
const HOLE_FROM: u64 = 3 << 30;
const HOLE_TO: u64 = 4 << 30;

/// Where a guest-physical address lies in the machine's memory laid end to end.
pub fn offset_of(gpa: u64, size: u64) -> Result<u64> {
    let offset = match gpa {
        _ if gpa < HOLE_FROM => gpa,
        _ if gpa < HOLE_TO => return Err(Error::NoMemory { gpa }),
        _ => gpa - (HOLE_TO - HOLE_FROM),
    };
    if offset < size { Ok(offset) } else { Err(Error::NoMemory { gpa }) }
}

pub fn gpa_of(offset: u64) -> u64 {
    if offset < HOLE_FROM { offset } else { offset + (HOLE_TO - HOLE_FROM) }
}

/// A source of pages, by offset in the machine's memory laid end to end.
pub trait PhysMem {
    fn size(&self) -> u64;
    /// Fills `into` with the page at `offset`, a multiple of the page size
    /// below `size`.
    fn page(&mut self, offset: u64, into: &mut Page) -> Result<()>;
    /// Fills `into`, whole pages, with those from `offset` on.
    fn pages(&mut self, offset: u64, into: &mut [u8]) -> Result<()> {
        for (n, page) in into.as_chunks_mut().0.iter_mut().enumerate() {
            self.page(offset + n as u64 * PAGE, page)?;
        }
        Ok(())
    }
    /// Gives `each` the page at each of `offsets`, in as short a time as the
    /// source can.
    fn many(&mut self, offsets: &[u64], each: &mut dyn FnMut(u64, &Page)) -> Result<()> {
        let mut page = [0; PAGE as usize];
        for offset in offsets {
            self.page(*offset, &mut page)?;
            each(*offset, &page);
        }
        Ok(())
    }
}

impl<T: PhysMem + ?Sized> PhysMem for Box<T> {
    fn size(&self) -> u64 {
        (**self).size()
    }
    fn page(&mut self, offset: u64, into: &mut Page) -> Result<()> {
        (**self).page(offset, into)
    }
    fn pages(&mut self, offset: u64, into: &mut [u8]) -> Result<()> {
        (**self).pages(offset, into)
    }
    fn many(&mut self, offsets: &[u64], each: &mut dyn FnMut(u64, &Page)) -> Result<()> {
        (**self).many(offsets, each)
    }
}

/// Keeps every page read, so that a walk sees one version of each, reads each
/// once, and can be counted and bounded.
pub struct Memory {
    source: RefCell<Box<dyn PhysMem>>,
    pages: RefCell<HashMap<u64, Rc<Page>>>,
    size: u64,
    budget: u64,
}

impl Memory {
    pub fn new(source: Box<dyn PhysMem>, budget: u64) -> Self {
        let size = source.size();
        Self { source: RefCell::new(source), pages: RefCell::default(), size, budget }
    }

    pub fn size(&self) -> u64 {
        self.size
    }

    /// Gives the source back, without the pages kept.
    pub fn into_source(self) -> Box<dyn PhysMem> {
        self.source.into_inner()
    }

    /// Reads all pages kept anew, all at once: what a walk took from memory
    /// before is what the next will want.
    ///
    /// # Errors
    ///
    /// When the source cannot be read.
    pub fn refresh(&self) -> Result<()> {
        let mut pages = self.pages.borrow_mut();
        let mut offsets: Vec<u64> = pages.keys().copied().collect();
        offsets.sort_unstable();
        pages.clear();
        self.source.borrow_mut().many(&offsets, &mut |offset, page| {
            pages.insert(offset, Rc::new(*page));
        })
    }

    /// How many pages were taken from the source.
    pub fn pages_read(&self) -> u64 {
        self.pages.borrow().len() as u64
    }

    /// The pages read so far, by offset.
    pub fn read_so_far(&self) -> BTreeMap<u64, Rc<Page>> {
        self.pages.borrow().iter().map(|(offset, page)| (*offset, page.clone())).collect()
    }

    pub fn page(&self, gpa: u64) -> Result<Rc<Page>> {
        let gpa = gpa & !(PAGE - 1);
        let offset = offset_of(gpa, self.size)?;
        if let Some(page) = self.pages.borrow().get(&offset) {
            return Ok(page.clone());
        }
        if self.pages_read() >= self.budget {
            return Err(Error::Budget { pages: self.budget });
        }
        let mut page = [0; PAGE as usize];
        self.source.borrow_mut().page(offset, &mut page).map_err(|error| match error {
            Error::NotCaptured { .. } => Error::NotCaptured { gpa },
            other => other,
        })?;
        let page = Rc::new(page);
        self.pages.borrow_mut().insert(offset, page.clone());
        Ok(page)
    }

    pub fn read(&self, gpa: u64, into: &mut [u8]) -> Result<()> {
        let mut done = 0;
        while done < into.len() {
            let at = gpa.checked_add(done as u64).ok_or(Error::NoMemory { gpa })?;
            let within = (at % PAGE) as usize;
            let count = (into.len() - done).min(PAGE as usize - within);
            into[done..done + count].copy_from_slice(&self.page(at)?[within..within + count]);
            done += count;
        }
        Ok(())
    }

    pub fn u64(&self, gpa: u64) -> Result<u64> {
        let mut bytes = [0; 8];
        self.read(gpa, &mut bytes)?;
        Ok(u64::from_le_bytes(bytes))
    }
}

/// Memory laid end to end in a file, or in anything that can be sought in.
pub struct Flat<F> {
    file: F,
    size: u64,
}

impl<F: Read + Seek> Flat<F> {
    pub fn new(mut file: F) -> std::io::Result<Self> {
        let size = file.seek(SeekFrom::End(0))? & !(PAGE - 1);
        Ok(Self { file, size })
    }
}

impl<F: Read + Seek> PhysMem for Flat<F> {
    fn size(&self) -> u64 {
        self.size
    }
    fn page(&mut self, offset: u64, into: &mut Page) -> Result<()> {
        self.file
            .seek(SeekFrom::Start(offset))
            .and_then(|_| self.file.read_exact(into))
            .map_err(|error| Error::Source(format!("reading the dump: {error}")))
    }
}

const MAGIC: &[u8; 8] = b"PLNSGT01";
const WHOLE: u64 = 1;

/// A file of pages: the magic, the size of the memory, flags, how many pages,
/// the offset of each in order, then the pages. A page a whole capture lacks
/// is zeros; a page any other lacks was never read.
pub fn write_pages<'a>(
    mut to: impl Write,
    size: u64,
    whole: bool,
    pages: impl ExactSizeIterator<Item = (u64, &'a Page)> + Clone,
) -> std::io::Result<()> {
    to.write_all(MAGIC)?;
    for word in [size, u64::from(whole) * WHOLE, pages.len() as u64] {
        to.write_all(&word.to_le_bytes())?;
    }
    for (offset, _) in pages.clone() {
        to.write_all(&offset.to_le_bytes())?;
    }
    for (_, page) in pages {
        to.write_all(page)?;
    }
    to.flush()
}

pub struct PagesFile<F> {
    file: F,
    size: u64,
    whole: bool,
    index: HashMap<u64, u64>,
}

impl<F: Read + Seek> PagesFile<F> {
    pub fn open(mut file: F) -> Result<Self> {
        let bad = |why: &str| Error::Source(format!("not a file of pages: {why}"));
        let length = file.seek(SeekFrom::End(0)).map_err(|e| bad(&e.to_string()))?;
        file.seek(SeekFrom::Start(0)).map_err(|e| bad(&e.to_string()))?;
        let mut word = || -> Result<[u8; 8]> {
            let mut bytes = [0; 8];
            file.read_exact(&mut bytes).map_err(|e| bad(&e.to_string()))?;
            Ok(bytes)
        };
        if &word()? != MAGIC {
            return Err(bad("another magic"));
        }
        let size = u64::from_le_bytes(word()?);
        let flags = u64::from_le_bytes(word()?);
        let count = u64::from_le_bytes(word()?);
        if count.checked_mul(PAGE + 8).and_then(|n| n.checked_add(32)) != Some(length) || size % PAGE != 0 {
            return Err(bad("its length is not what it says it holds"));
        }
        let mut index = HashMap::new();
        for at in 0..count {
            let offset = u64::from_le_bytes(word()?);
            if offset % PAGE != 0 || offset >= size || index.insert(offset, 32 + count * 8 + at * PAGE).is_some() {
                return Err(bad("a page out of place"));
            }
        }
        Ok(Self { file, size, whole: flags & WHOLE != 0, index })
    }
}

impl<F: Read + Seek> PhysMem for PagesFile<F> {
    fn size(&self) -> u64 {
        self.size
    }
    fn page(&mut self, offset: u64, into: &mut Page) -> Result<()> {
        match self.index.get(&offset) {
            Some(at) => self
                .file
                .seek(SeekFrom::Start(*at))
                .and_then(|_| self.file.read_exact(into))
                .map_err(|error| Error::Source(format!("reading the capture: {error}"))),
            None if self.whole => {
                into.fill(0);
                Ok(())
            }
            None => Err(Error::NotCaptured { gpa: gpa_of(offset) }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn the_hole_below_4_gib_is_no_memory() {
        let size = 5 << 30;
        assert_eq!(offset_of(HOLE_FROM - 1, size), Ok(HOLE_FROM - 1));
        assert_eq!(offset_of(HOLE_FROM, size), Err(Error::NoMemory { gpa: HOLE_FROM }));
        assert_eq!(offset_of(HOLE_TO, size), Ok(HOLE_FROM));
        assert_eq!(offset_of(HOLE_TO + (2 << 30), size), Err(Error::NoMemory { gpa: HOLE_TO + (2 << 30) }));
        assert_eq!(gpa_of(HOLE_FROM), HOLE_TO);
        assert!(offset_of(u64::MAX, size).is_err());
    }

    #[test]
    fn a_file_of_pages_gives_back_what_was_put_in() {
        let page = [7; PAGE as usize];
        for whole in [true, false] {
            let mut file = Vec::new();
            write_pages(&mut file, 4 * PAGE, whole, [(PAGE, &page)].into_iter()).unwrap();
            let memory = Memory::new(Box::new(PagesFile::open(Cursor::new(file)).unwrap()), 10);
            assert_eq!(memory.u64(PAGE).unwrap(), 0x0707_0707_0707_0707);
            let other = memory.u64(0);
            if whole { assert_eq!(other, Ok(0)) } else { assert_eq!(other, Err(Error::NotCaptured { gpa: 0 })) }
        }
    }

    #[test]
    fn a_file_of_pages_that_lies_is_refused() {
        let page = [7; PAGE as usize];
        let mut file = Vec::new();
        write_pages(&mut file, 4 * PAGE, true, [(PAGE, &page)].into_iter()).unwrap();
        for (at, value) in [(0, 0), (24, 200), (31, 0xff), (32, 1), (34, 0xff)] {
            let mut bad = file.clone();
            bad[at] = value;
            assert!(PagesFile::open(Cursor::new(bad)).is_err(), "byte {at}");
        }
        assert!(PagesFile::open(Cursor::new(&file[..file.len() - 1])).is_err());
    }

    #[test]
    fn reads_cross_pages_and_stop_at_the_budget() {
        let mut bytes = vec![0; 3 * PAGE as usize];
        bytes[PAGE as usize - 4..PAGE as usize + 4].copy_from_slice(&[1, 2, 3, 4, 5, 6, 7, 8]);
        let memory = Memory::new(Box::new(Flat::new(Cursor::new(bytes)).unwrap()), 2);
        assert_eq!(memory.u64(PAGE - 4).unwrap().to_le_bytes(), [1, 2, 3, 4, 5, 6, 7, 8]);
        assert_eq!(memory.pages_read(), 2);
        assert_eq!(memory.u64(2 * PAGE), Err(Error::Budget { pages: 2 }));
    }
}
