//! Finds the kernel: where it was loaded, where it runs, and its page tables.

use crate::kernel::Kernel;
use crate::mem::{Memory, gpa_of};
use crate::paging::{Levels, translate};
use crate::profile::Profile;
use crate::{Error, Result};

/// The virtual address that `phys_base` counts from (`__START_KERNEL_map`).
const KERNEL_MAP: u64 = 0xffff_ffff_8000_0000;
/// The kernel is loaded, and slid, by whole steps of this
/// (`CONFIG_PHYSICAL_ALIGN`).
const STEP: u64 = 2 << 20;
/// How far the kernel can be slid (`KERNEL_IMAGE_SIZE`).
const MOST_SLIDE: u64 = 1 << 30;

/// Looks for the profile's kernel at every place it can have been loaded.
pub fn locate<'a>(memory: &'a Memory, profile: &'a Profile) -> Result<Kernel<'a>> {
    let mut refused = None;
    let mut wanted = profile.banner.clone().into_bytes();
    wanted.push(0);
    let banner = profile.symbol("linux_banner")?.wrapping_sub(profile.symbol("_text")?);
    let mut found = vec![0; wanted.len()];
    for offset in (0..memory.size()).step_by(STEP as usize) {
        let text = gpa_of(offset);
        match memory.read(text + banner, &mut found) {
            Ok(()) if found == wanted => {}
            Ok(()) | Err(Error::NoMemory { .. } | Error::NotCaptured { .. }) => continue,
            Err(error) => return Err(error),
        }
        // The same words may lie elsewhere, as in a copy of the image: only a
        // place where everything else holds too is the kernel's.
        match at(memory, profile, text) {
            Ok(kernel) => return Ok(kernel),
            Err(error @ Error::Budget { .. }) => return Err(error),
            Err(error) => refused = Some((text, error)),
        }
    }
    Err(Error::NoKernel(match refused {
        Some((text, error)) => format!("a kernel's banner is at physical {text:#x}, but the rest does not hold: {error}"),
        None => "this kernel was not found in the machine's memory: it is another one, or it has not started".into(),
    }))
}

/// Checks that the kernel is at `text`, where another machine of the same
/// family has it, without looking for it.
pub fn at<'a>(memory: &'a Memory, profile: &'a Profile, text: u64) -> Result<Kernel<'a>> {
    let linked = profile.symbol("_text")?;
    let physical = |name: &str| -> Result<u64> { Ok(text + profile.symbol(name)?.wrapping_sub(linked)) };
    let phys_base = memory.u64(physical("phys_base")?)?;
    let slide = text.wrapping_sub(linked.wrapping_sub(KERNEL_MAP)).wrapping_sub(phys_base);
    if slide % STEP != 0 || slide >= MOST_SLIDE {
        return Err(Error::Invalid(format!("the kernel would be slid by {slide:#x}")));
    }
    let root = physical("init_top_pgt")?;
    let shift = memory.u64(physical("pgdir_shift")?)? as u32;
    let levels = match shift {
        39 => Levels::Four,
        48 => Levels::Five,
        other => return Err(Error::Invalid(format!("pgdir_shift is {other}"))),
    };
    // The tables must agree on where the kernel is, and on where the map of
    // all memory begins.
    if translate(memory, root, levels, linked.wrapping_add(slide))? != text {
        return Err(Error::Invalid("the page tables put the kernel elsewhere".into()));
    }
    let direct = memory.u64(physical("page_offset_base")?)?;
    if translate(memory, root, levels, direct.wrapping_add(text))? != text {
        return Err(Error::Invalid("the page tables put the direct map elsewhere".into()));
    }
    let kernel = Kernel::new(memory, profile, root, levels, slide, phys_base, direct, text);
    kernel.check_first_task()?;
    Ok(kernel)
}
