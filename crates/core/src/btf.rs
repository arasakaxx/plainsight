//! Reads structures' sizes and fields from BTF, the table of types a kernel
//! carries for its own use (`Documentation/bpf/btf.rst`).

use std::collections::BTreeMap;

use crate::profile::Type;
use crate::{Error, Result};

const MAGIC: u16 = 0xeb9f;
const STRUCT: u32 = 4;
const UNION: u32 = 5;
const MODIFIERS: [u32; 5] = [8, 9, 10, 11, 18];
/// Unnamed structures inside unnamed structures: more than any has.
const MOST_DEPTH: usize = 16;

fn invalid(what: &str) -> Error {
    Error::Invalid(format!("the table of types is not whole: {what}"))
}

struct Table<'a> {
    types: &'a [u8],
    strings: &'a [u8],
    /// Where each type begins, by its number less one.
    at: Vec<usize>,
}

impl Table<'_> {
    fn u32(&self, at: usize) -> Result<u32> {
        let four = self.types.get(at..).and_then(|rest| rest.first_chunk()).ok_or_else(|| invalid("it ends early"))?;
        Ok(u32::from_le_bytes(*four))
    }

    fn name(&self, at: usize) -> Result<&[u8]> {
        let from = self.strings.get(self.u32(at)? as usize..).ok_or_else(|| invalid("a name is outside it"))?;
        from.split(|byte| *byte == 0).next().ok_or_else(|| invalid("a name does not end"))
    }

    /// The kind of the type, how many parts it has, and whether its fields say
    /// how many bits they have.
    fn info(&self, at: usize) -> Result<(u32, usize, bool)> {
        let info = self.u32(at + 4)?;
        Ok((info >> 24 & 0x1f, (info & 0xffff) as usize, info >> 31 != 0))
    }

    /// The fields of a structure, those of the unnamed ones in it among them,
    /// as C has them.
    fn fields(&self, at: usize, base: u64, depth: usize, into: &mut BTreeMap<String, u64>) -> Result<()> {
        let (_, count, bits) = self.info(at)?;
        for n in 0..count {
            let field = at + 12 + n * 12;
            let mut offset = self.u32(field + 8)?;
            if bits {
                if offset >> 24 != 0 {
                    continue;
                }
                offset &= 0xff_ffff;
            }
            let offset = base + u64::from(offset / 8);
            let name = self.name(field)?;
            if !name.is_empty() {
                into.insert(String::from_utf8_lossy(name).into_owned(), offset);
                continue;
            }
            let mut of = self.u32(field + 4)?;
            for _ in 0..MOST_DEPTH {
                let Some(inner) = (of as usize).checked_sub(1).and_then(|n| self.at.get(n)).copied() else { break };
                match self.info(inner)?.0 {
                    STRUCT | UNION if depth < MOST_DEPTH => {
                        self.fields(inner, offset, depth + 1, into)?;
                        break;
                    }
                    kind if MODIFIERS.contains(&kind) => of = self.u32(inner + 8)?,
                    _ => break,
                }
            }
        }
        Ok(())
    }
}

/// Those of `wanted` that the table has, with those fields it has.
pub fn types(table: &[u8], wanted: &[(&str, &[&str])]) -> Result<BTreeMap<String, Type>> {
    let word = |at: usize| -> Result<usize> {
        let four = table.get(at..).and_then(|rest| rest.first_chunk()).ok_or_else(|| invalid("it has no head"))?;
        Ok(u32::from_le_bytes(*four) as usize)
    };
    if table.first_chunk().map(|two| u16::from_le_bytes(*two)) != Some(MAGIC) {
        return Err(invalid("it does not begin as one"));
    }
    let head = word(4)?;
    let part = |offset: usize, length: usize| -> Result<&[u8]> {
        table.get(head.saturating_add(offset)..).and_then(|rest| rest.get(..length)).ok_or_else(|| invalid("a part is outside it"))
    };
    let mut all = Table { types: part(word(8)?, word(12)?)?, strings: part(word(16)?, word(20)?)?, at: Vec::new() };
    let mut at = 0;
    while at < all.types.len() {
        all.at.push(at);
        let (kind, count, _) = all.info(at)?;
        at += 12 + match kind {
            1 | 14 | 17 => 4,
            3 => 12,
            4 | 5 | 15 | 19 => count * 12,
            6 | 13 => count * 8,
            2 | 7..=12 | 16 | 18 => 0,
            _ => return Err(invalid("it has a kind of type that is not known")),
        };
    }
    let mut found: BTreeMap<String, Type> = BTreeMap::new();
    for &at in &all.at {
        if all.info(at)?.0 != STRUCT {
            continue;
        }
        let name = all.name(at)?;
        let Some((name, wanted)) = wanted.iter().find(|(wanted, _)| wanted.as_bytes() == name) else { continue };
        let mut fields = BTreeMap::new();
        all.fields(at, 0, 0, &mut fields)?;
        fields.retain(|field, _| wanted.contains(&field.as_str()));
        let this = Type { size: all.u32(at + 8)?.into(), fields };
        match found.get(*name) {
            Some(other) if other.size != this.size || other.fields != this.fields => {
                // Another part of the kernel has one of the same name. The
                // one that has more of what is wanted is the one meant.
                if this.fields.len() == other.fields.len() {
                    return Err(Error::Invalid(format!("the kernel has two different structures called {name}")));
                }
                if this.fields.len() > other.fields.len() {
                    found.insert((*name).to_owned(), this);
                }
            }
            Some(_) => {}
            None => {
                found.insert((*name).to_owned(), this);
            }
        }
    }
    Ok(found)
}
