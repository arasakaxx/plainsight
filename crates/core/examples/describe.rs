//! `describe FILE` prints the profile a kernel's own tables give, from a file
//! of memory laid end to end.
use plainsight_core::{kallsyms::describe, mem::Flat};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path = std::env::args().nth(1).ok_or("usage: describe FILE")?;
    let found = describe(&mut Flat::new(std::fs::File::open(path)?)?)?;
    eprintln!("{} symbols, _text at {:#x}", found.symbols, found.text);
    println!("{}", serde_json::to_string_pretty(&found.profile)?);
    Ok(())
}
