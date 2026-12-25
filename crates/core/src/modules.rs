//! The modules the kernel has loaded.

use serde::{Deserialize, Serialize};

use crate::Result;
use crate::kernel::Kernel;
use crate::tasks::list;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Module {
    pub name: String,
    pub size: u64,
    /// How many use it.
    pub used: u32,
    pub live: bool,
}

/// How many kinds of memory a module has (`MOD_MEM_NUM_TYPES`).
const KINDS: u64 = 7;

pub fn modules(kernel: &Kernel, doubts: &mut Vec<String>) -> Result<Vec<Module>> {
    let link = kernel.field("module", "list")?;
    let mut modules = Vec::new();
    for entry in list(kernel, kernel.symbol("modules")?, "the list of modules", doubts) {
        let at = entry.wrapping_sub(link);
        let read = (|| {
            let name: [u8; 56] = kernel.bytes(at.wrapping_add(kernel.field("module", "name")?))?;
            let memory = at.wrapping_add(kernel.field("module", "mem")?);
            let mut size = 0u64;
            for kind in 0..KINDS {
                size += u64::from(kernel.u32_at(memory.wrapping_add(kind * kernel.size("module_memory")?), "module_memory", "size")?);
            }
            Ok(Module {
                name: crate::tasks::text(&name),
                size,
                // The kernel counts itself as one.
                used: kernel.u32_at(at, "module", "refcnt")?.wrapping_sub(1),
                live: kernel.u32_at(at, "module", "state")? == 0,
            })
        })();
        match read {
            Ok(module) => modules.push(module),
            Err(error @ (crate::Error::Budget { .. } | crate::Error::Source(_) | crate::Error::Profile(_))) => return Err(error),
            Err(error) => doubts.push(format!("the module at {at:#x} cannot be read: {error}")),
        }
    }
    modules.sort();
    Ok(modules)
}
