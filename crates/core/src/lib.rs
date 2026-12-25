//! Finds a Linux guest's kernel in the guest's physical memory and walks its
//! structures. Every byte read is the guest's and so is not to be trusted:
//! each walk is bounded, and says when what it read does not hold together.
#![forbid(unsafe_code)]

pub mod btf;
pub mod error;
pub mod family;
pub mod kallsyms;
pub mod kernel;
pub mod locate;
pub mod mem;
pub mod modules;
pub mod net;
pub mod paging;
pub mod profile;
pub mod snapshot;
pub mod tasks;

pub use error::{Error, Result};
