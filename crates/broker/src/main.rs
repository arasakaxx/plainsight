//! `plainsight-broker MACHINE` answers questions about one machine's memory
//! on its standard input and output, for as long as they are open. It parses
//! nothing the machine wrote, and can only read.
//!
//! It first says `u32 regions`, then for each `name[64] own[64] u64 size`.
//! A question is `u8 kind, u32 region, u64 from, u32 pages`; numbers are
//! little endian. An answer is `u8 0` and what was asked for, or `u8 1, u32
//! length` and why not.
//! - kind 1, read: `pages` pages from byte `from` of the region.
//! - kind 2, holds: `u32 count`, then `u64 from, u64 size` for each run of
//!   pages in the region's own layer.
//!
//! `plainsight-broker --layers` prints the worker's record of which layers
//! each machine's memory lies over, a file only root can read, and ends.

mod abi;

use std::fs::File;
use std::io::{self, BufWriter, Read, Write};

fn main() -> std::process::ExitCode {
    match run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("plainsight-broker: {error}");
            std::process::ExitCode::FAILURE
        }
    }
}

/// A private file of virtax's worker, of 0.1.21: its form may change.
const RECORD: &str = "/var/lib/virtax/worker/held.json";
const MOST_RECORD: u64 = 16 << 20;

fn machine_id(text: &str) -> bool {
    text.strip_prefix("mch_").is_some_and(|rest| rest.len() == 20 && rest.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)))
}

fn run() -> io::Result<()> {
    let mut arguments = std::env::args().skip(1);
    let (Some(machine), None) = (arguments.next(), arguments.next()) else {
        return Err(io::Error::other("usage: plainsight-broker MACHINE-ID | --layers"));
    };
    if machine == "--layers" {
        let record = File::open(RECORD).map_err(|error| io::Error::new(error.kind(), format!("{RECORD}: {error}")))?;
        return io::copy(&mut record.take(MOST_RECORD), &mut io::stdout()).map(|_| ());
    }
    if !machine_id(&machine) {
        return Err(io::Error::other("that is not a machine's id"));
    }
    let version = std::fs::read_to_string(abi::VERSION_FILE)
        .map_err(|error| io::Error::other(format!("virtax's host module is not loaded here ({error})")))?;
    if version.trim() != abi::VERSION.to_string() {
        return Err(io::Error::other(format!(
            "virtax's host module speaks version {} and this program {}",
            version.trim(),
            abi::VERSION
        )));
    }
    let device = File::open(abi::DEVICE).map_err(|error| io::Error::new(error.kind(), format!("{}: {error}", abi::DEVICE)))?;
    let mut memory = [0; 64];
    let name = format!("virtax-{machine}");
    memory[..name.len()].copy_from_slice(name.as_bytes());
    let regions: Vec<abi::Listed> = abi::regions(&device)?.into_iter().filter(|region| region.memory == memory).collect();

    let mut input = io::stdin().lock();
    let mut output = BufWriter::with_capacity(1 << 20, io::stdout().lock());
    output.write_all(&(regions.len() as u32).to_le_bytes())?;
    for region in &regions {
        output.write_all(&region.region)?;
        output.write_all(&region.own)?;
        output.write_all(&region.size.to_le_bytes())?;
    }
    output.flush()?;

    let mut buffer = vec![0; abi::MOST_PAGES * 4096];
    let mut question = [0; 17];
    loop {
        match input.read_exact(&mut question) {
            Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => return Ok(()),
            other => other?,
        }
        let region = u32::from_le_bytes(question[1..5].try_into().unwrap()) as usize;
        let from = u64::from_le_bytes(question[5..13].try_into().unwrap());
        let pages = u32::from_le_bytes(question[13..17].try_into().unwrap()) as usize;
        match answer(&device, &regions, question[0], region, from, pages, &mut buffer) {
            Ok(Answer::Pages(bytes)) => {
                output.write_all(&[0])?;
                output.write_all(bytes)?;
            }
            Ok(Answer::Runs(runs)) => {
                output.write_all(&[0])?;
                output.write_all(&(runs.len() as u32).to_le_bytes())?;
                for run in runs {
                    output.write_all(&run.from.to_le_bytes())?;
                    output.write_all(&run.size.to_le_bytes())?;
                }
            }
            Err(error) => {
                let why = error.to_string();
                output.write_all(&[1])?;
                output.write_all(&(why.len() as u32).to_le_bytes())?;
                output.write_all(why.as_bytes())?;
            }
        }
        output.flush()?;
    }
}

enum Answer<'a> {
    Pages(&'a [u8]),
    Runs(Vec<abi::Pages>),
}

fn answer<'a>(
    device: &File,
    regions: &[abi::Listed],
    kind: u8,
    region: usize,
    from: u64,
    pages: usize,
    buffer: &'a mut [u8],
) -> io::Result<Answer<'a>> {
    let region = regions.get(region).ok_or_else(|| io::Error::other("the machine has no such region"))?;
    match kind {
        1 => {
            let size = pages as u64 * 4096;
            if pages == 0 || pages > abi::MOST_PAGES || from % 4096 != 0 || from.checked_add(size).is_none_or(|end| end > region.size) {
                return Err(io::Error::other("the pages asked for are not the region's"));
            }
            let buffer = &mut buffer[..size as usize];
            abi::read(device, &region.region, from, buffer)?;
            Ok(Answer::Pages(buffer))
        }
        2 => Ok(Answer::Runs(abi::holds(device, &region.own)?)),
        _ => Err(io::Error::other("no such question")),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_a_machine_id_is_one() {
        assert!(super::machine_id("mch_f088cbee30b81d5b93ad"));
        for bad in ["", "mch_", "mch_f088cbee30b81d5b93a", "mch_f088cbee30b81d5b93aG", "mch_../../../../etc/pass", "web-1"] {
            assert!(!super::machine_id(bad), "{bad}");
        }
    }
}
