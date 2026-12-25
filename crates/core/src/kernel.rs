//! A kernel that was found: its symbols, fields and virtual memory.

use crate::mem::Memory;
use crate::paging::{Levels, translate};
use crate::profile::Profile;
use crate::{Error, Result};

pub struct Kernel<'a> {
    pub memory: &'a Memory,
    pub profile: &'a Profile,
    /// The physical address of the kernel's own top page table.
    pub root: u64,
    pub levels: Levels,
    /// How far the kernel runs from where it was linked.
    pub slide: u64,
    pub phys_base: u64,
    /// Where the map of all physical memory begins.
    pub direct: u64,
    /// Where the kernel was loaded.
    pub text: u64,
}

impl<'a> Kernel<'a> {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        memory: &'a Memory,
        profile: &'a Profile,
        root: u64,
        levels: Levels,
        slide: u64,
        phys_base: u64,
        direct: u64,
        text: u64,
    ) -> Self {
        Self { memory, profile, root, levels, slide, phys_base, direct, text }
    }

    /// Reads what was read of the machine so far anew.
    pub fn refresh(&self) -> Result<()> {
        self.memory.refresh()
    }

    pub fn symbol(&self, name: &str) -> Result<u64> {
        Ok(self.profile.symbol(name)?.wrapping_add(self.slide))
    }

    pub fn field(&self, of: &str, name: &str) -> Result<u64> {
        self.profile.field(of, name)
    }

    pub fn size(&self, of: &str) -> Result<u64> {
        self.profile.types.get(of).map(|of| of.size).ok_or_else(|| Error::Profile(format!("the profile has no type {of}")))
    }

    pub fn bytes<const N: usize>(&self, va: u64) -> Result<[u8; N]> {
        let mut bytes = [0; N];
        self.read(va, &mut bytes)?;
        Ok(bytes)
    }

    pub fn read(&self, va: u64, into: &mut [u8]) -> Result<()> {
        self.read_through(self.root, va, into)
    }

    /// Reads by other page tables, such as a process's.
    pub fn read_through(&self, root: u64, va: u64, into: &mut [u8]) -> Result<()> {
        let mut done = 0;
        while done < into.len() {
            let at = va.checked_add(done as u64).ok_or(Error::NotMapped { va })?;
            let count = (into.len() - done).min(4096 - (at % 4096) as usize);
            let gpa = translate(self.memory, root, self.levels, at)?;
            self.memory.read(gpa, &mut into[done..done + count])?;
            done += count;
        }
        Ok(())
    }

    pub fn u64(&self, va: u64) -> Result<u64> {
        Ok(u64::from_le_bytes(self.bytes(va)?))
    }

    pub fn u32(&self, va: u64) -> Result<u32> {
        Ok(u32::from_le_bytes(self.bytes(va)?))
    }

    /// The field `name` of the `of` at `va`, as eight bytes.
    pub fn u64_at(&self, va: u64, of: &str, name: &str) -> Result<u64> {
        self.u64(va.wrapping_add(self.field(of, name)?))
    }

    pub fn u32_at(&self, va: u64, of: &str, name: &str) -> Result<u32> {
        self.u32(va.wrapping_add(self.field(of, name)?))
    }

    /// The task every kernel starts with must look as it always does.
    pub(crate) fn check_first_task(&self) -> Result<()> {
        let task = self.symbol("init_task")?;
        let mut comm = [0; 16];
        self.read(task.wrapping_add(self.field("task_struct", "comm")?), &mut comm)?;
        if self.u32_at(task, "task_struct", "pid")? != 0 || !comm.starts_with(b"swapper") {
            return Err(Error::Invalid("the first task is not the idle one".into()));
        }
        let tasks = task.wrapping_add(self.field("task_struct", "tasks")?);
        let next = self.u64(tasks)?;
        if self.u64(next.wrapping_add(8))? != tasks {
            return Err(Error::Invalid("the list of tasks does not come back to the first".into()));
        }
        Ok(())
    }
}
