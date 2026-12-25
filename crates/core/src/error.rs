use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// The guest has no memory at this physical address.
    NoMemory { gpa: u64 },
    /// A capture that holds only some pages does not hold this one.
    NotCaptured { gpa: u64 },
    /// The page tables map nothing here.
    NotMapped { va: u64 },
    /// The walk used up the pages it was allowed.
    Budget { pages: u64 },
    /// The source of the pages failed.
    Source(String),
    /// No kernel the profile describes was found.
    NoKernel(String),
    /// What was read contradicts itself.
    Invalid(String),
    /// The profile lacks a symbol or field.
    Profile(String),
}

pub type Result<T> = std::result::Result<T, Error>;

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoMemory { gpa } => write!(f, "the machine has no memory at physical {gpa:#x}"),
            Self::NotCaptured { gpa } => write!(f, "the capture does not hold the page at physical {gpa:#x}"),
            Self::NotMapped { va } => write!(f, "nothing is mapped at {va:#x}"),
            Self::Budget { pages } => write!(f, "gave up after {pages} pages"),
            Self::Source(why) | Self::NoKernel(why) | Self::Invalid(why) | Self::Profile(why) => f.write_str(why),
        }
    }
}

impl std::error::Error for Error {}
