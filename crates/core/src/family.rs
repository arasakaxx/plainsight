//! Machines that came from one point. The host module keeps each machine's
//! memory as its own layer over the layers it shares with the others: a page
//! that is not in a machine's own layer is, byte for byte, the page every
//! machine over the same layers sees there. So it is read once for them all.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use crate::Result;
use crate::mem::{PAGE, Page, PhysMem};

/// The pages read so far that are the family's and not one machine's.
#[derive(Default)]
pub struct Shared {
    pages: RefCell<HashMap<u64, Page>>,
}

/// Where a member's pages came from.
#[derive(Default)]
pub struct Counts {
    /// Read of this machine's own layer.
    pub own: Cell<u64>,
    /// Read through this machine for the first time, and kept for the others.
    pub first: Cell<u64>,
    /// Known already.
    pub known: Cell<u64>,
}

/// One machine of a family, held still. `own` says which pages are in its own
/// layer, and is true only for as long as the machine does not run.
pub struct Member {
    source: Box<dyn PhysMem>,
    own: Vec<(u64, u64)>,
    shared: Rc<Shared>,
    counts: Rc<Counts>,
}

impl Member {
    pub fn new(source: Box<dyn PhysMem>, mut own: Vec<(u64, u64)>, shared: Rc<Shared>) -> (Self, Rc<Counts>) {
        own.sort_unstable();
        let counts = Rc::new(Counts::default());
        (Self { source, own, shared, counts: counts.clone() }, counts)
    }

    fn is_own(&self, offset: u64) -> bool {
        let after = self.own.partition_point(|(from, _)| *from <= offset);
        after > 0 && offset - self.own[after - 1].0 < self.own[after - 1].1
    }
}

impl PhysMem for Member {
    fn size(&self) -> u64 {
        self.source.size()
    }

    fn page(&mut self, offset: u64, into: &mut Page) -> Result<()> {
        let count = |of: &Cell<u64>| of.set(of.get() + 1);
        if self.is_own(offset & !(PAGE - 1)) {
            count(&self.counts.own);
            return self.source.page(offset, into);
        }
        if let Some(page) = self.shared.pages.borrow().get(&offset) {
            count(&self.counts.known);
            into.copy_from_slice(page);
            return Ok(());
        }
        self.source.page(offset, into)?;
        count(&self.counts.first);
        self.shared.pages.borrow_mut().insert(offset, *into);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mem::Flat;
    use std::io::Cursor;

    #[test]
    fn a_machine_sees_its_own_pages_and_the_familys() {
        let shared = Rc::new(Shared::default());
        let machine = |fill: u8, own| {
            let mut bytes = vec![9; 4 * PAGE as usize];
            bytes[PAGE as usize..3 * PAGE as usize].fill(fill);
            Member::new(Box::new(Flat::new(Cursor::new(bytes)).unwrap()), own, shared.clone())
        };
        let see = |member: &mut Member| -> Vec<u8> {
            (0..4).map(|n| { let mut page = [0; PAGE as usize]; member.page(n * PAGE, &mut page).unwrap(); page[0] }).collect()
        };
        let (mut one, counts) = machine(1, vec![(PAGE, 2 * PAGE)]);
        assert_eq!(see(&mut one), [9, 1, 1, 9]);
        assert_eq!((counts.own.get(), counts.first.get(), counts.known.get()), (2, 2, 0));
        let (mut two, counts) = machine(2, vec![(2 * PAGE, PAGE), (PAGE, PAGE)]);
        assert_eq!(see(&mut two), [9, 2, 2, 9]);
        assert_eq!((counts.own.get(), counts.first.get(), counts.known.get()), (2, 0, 2));
    }
}
