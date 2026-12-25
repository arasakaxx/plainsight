//! The three calls of virtax's host module that only read, and their
//! arguments, declared after `worker/kernel/c/abi.h` of virtax 0.1.21
//! ("GPL-2.0-only OR MIT", taken here under MIT; see NOTICE). The module's
//! other calls change what it holds and are left out on purpose.

use std::fs::File;
use std::io;
use std::os::fd::AsRawFd;

pub const DEVICE: &str = "/dev/virtax-control";
pub const VERSION_FILE: &str = "/sys/module/virtax_host/parameters/abi";
pub const VERSION: u32 = 2;

pub type Name = [u8; 64];

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct Pages {
    pub from: u64,
    pub size: u64,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Listed {
    pub region: Name,
    pub own: Name,
    pub memory: Name,
    pub size: u64,
    pub held: u64,
    pub away: u64,
    pub taken: u32,
    pub mapped: u32,
}

#[repr(C)]
struct Regions {
    entries: u64,
    capacity: u64,
    from: u64,
    count: u64,
    total: u64,
}

#[repr(C)]
struct Read {
    region: Name,
    from: u64,
    size: u64,
    buffer: u64,
    zeros: u64,
    capacity: u64,
    count: u64,
    failure: u32,
    reserved: u32,
}

#[repr(C)]
struct Holds {
    layer: Name,
    runs: u64,
    capacity: u64,
    count: u64,
    failure: u32,
    reserved: u32,
}

const _: () = assert!(size_of::<Listed>() == 224 && size_of::<Regions>() == 40);
const _: () = assert!(size_of::<Read>() == 120 && size_of::<Holds>() == 96);

const fn read_write<T>(number: u32) -> u32 {
    (3 << 30) | ((size_of::<T>() as u32) << 16) | ((b'x' as u32) << 8) | number
}

/// The most regions the module lists in one call.
const MOST_LISTED: usize = 4096;
/// The most pages asked for in one read: the module looks up 64 under one
/// lock, so more would only make one call longer.
pub const MOST_PAGES: usize = 64;

fn call<T>(device: &File, request: u32, argument: &mut T) -> io::Result<()> {
    // SAFETY: each caller passes the struct its request takes, whose pointers
    // are to buffers that live through the call and are as long as it says.
    match unsafe { libc::ioctl(device.as_raw_fd(), request as _, std::ptr::from_mut(argument)) } {
        0 => Ok(()),
        _ => Err(io::Error::last_os_error()),
    }
}

fn refused(failure: u32) -> io::Result<()> {
    match failure {
        0 => Ok(()),
        1 => Err(io::Error::new(io::ErrorKind::NotFound, "the host module has no such layer")),
        2 => Err(io::Error::new(io::ErrorKind::NotFound, "the host module has no such region: the machine stopped or moved")),
        other => Err(io::Error::other(format!("the host module answered {other}"))),
    }
}

pub fn regions(device: &File) -> io::Result<Vec<Listed>> {
    let none = Listed { region: [0; 64], own: [0; 64], memory: [0; 64], size: 0, held: 0, away: 0, taken: 0, mapped: 0 };
    let mut all = Vec::new();
    loop {
        let mut some = vec![none; MOST_LISTED];
        let mut argument =
            Regions { entries: some.as_mut_ptr() as u64, capacity: some.len() as u64, from: all.len() as u64, count: 0, total: 0 };
        call(device, read_write::<Regions>(16), &mut argument)?;
        let count = (argument.count as usize).min(some.len());
        all.extend_from_slice(&some[..count]);
        if count == 0 || all.len() as u64 >= argument.total {
            return Ok(all);
        }
    }
}

/// Reads whole pages of a region into `buffer`. The module only names the
/// pages that are all zeros, so the buffer is cleared first.
pub fn read(device: &File, region: &Name, from: u64, buffer: &mut [u8]) -> io::Result<()> {
    assert!(from % 4096 == 0 && buffer.len() % 4096 == 0 && buffer.len() / 4096 <= MOST_PAGES);
    buffer.fill(0);
    let mut zeros = [Pages::default(); MOST_PAGES];
    let mut argument = Read {
        region: *region,
        from,
        size: buffer.len() as u64,
        buffer: buffer.as_mut_ptr() as u64,
        zeros: zeros.as_mut_ptr() as u64,
        capacity: zeros.len() as u64,
        count: 0,
        failure: 0,
        reserved: 0,
    };
    call(device, read_write::<Read>(14), &mut argument)?;
    refused(argument.failure)
}

/// The runs of pages a layer itself holds.
pub fn holds(device: &File, layer: &Name) -> io::Result<Vec<Pages>> {
    let mut runs = vec![Pages::default(); 4096];
    loop {
        let mut argument =
            Holds { layer: *layer, runs: runs.as_mut_ptr() as u64, capacity: runs.len() as u64, count: 0, failure: 0, reserved: 0 };
        let answer = call(device, read_write::<Holds>(8), &mut argument);
        let count = argument.count as usize;
        match answer {
            // The layer grew while it was listed: ask again with more room.
            Err(error) if error.raw_os_error() == Some(libc::ENOSPC) && count <= 1 << 28 => {
                let more = count.max(runs.len()) * 2;
                runs = vec![Pages::default(); more];
            }
            Err(error) => return Err(error),
            Ok(()) => {
                refused(argument.failure)?;
                runs.truncate(count);
                return Ok(runs);
            }
        }
    }
}
