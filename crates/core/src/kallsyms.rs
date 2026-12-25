//! Describes a kernel nothing is known of, from what it carries itself: its
//! table of symbols (kallsyms) and its table of types (BTF).
//!
//! Both are constant data in the kernel's image, which lies in one piece in
//! physical memory. So they can be found and read without knowing where the
//! kernel runs or what its page tables are, and while the machine runs.
//! The forms are those that `scripts/kallsyms.c` writes: in 7.0 each
//! symbol is an offset from its own entry, before that from a base, and until
//! 6.14 one that says apart what is each processor's own.

use std::collections::BTreeMap;

use crate::btf;
use crate::mem::{PAGE, PhysMem, gpa_of};
use crate::profile::{Hex, Profile, SYMBOLS, TYPES};
use crate::{Error, Result};

/// Where every x86-64 distribution kernel is linked to run. Only the sum of
/// this and the slide counts, and the slide is worked out from this.
const LINKED: u64 = 0xffff_ffff_8100_0000;
/// Tokens for the ten digits, which lie side by side in the table of tokens.
const DIGITS: &[u8; 20] = b"0\x001\x002\x003\x004\x005\x006\x007\x008\x009\x00";
const DIGIT: usize = b'0' as usize;
/// Puts what is not in the image far below all that is.
const EACH_PROCESSOR: i64 = -(1 << 40);
const GROUP: u64 = 1 << 20;
/// More than any kernel has.
const MOST_SYMBOLS: usize = 1 << 20;
const MOST_NAMES: usize = 32 << 20;
const MOST_BTF: u64 = 64 << 20;

/// A kernel described by its own tables, and where it lies.
pub struct Found {
    pub profile: Profile,
    /// The physical address of its `_text`.
    pub text: u64,
    /// How many symbols its table has.
    pub symbols: usize,
}

/// Looks through all memory for a kernel's table of tokens, and reads the
/// kernel's description from there.
pub fn describe(source: &mut dyn PhysMem) -> Result<Found> {
    let mut group = vec![0; (GROUP + PAGE) as usize];
    let mut refused = None;
    for from in (0..source.size()).step_by(GROUP as usize) {
        // A page more, for what lies across two groups.
        let count = (GROUP + PAGE).min(source.size() - from) as usize;
        source.pages(from, &mut group[..count])?;
        for at in find(&group[..count], DIGITS).take_while(|at| *at < GROUP as usize) {
            match tables(source, from + at as u64) {
                Ok(Some(found)) => return Ok(found),
                // Ten digits, but no table: fonts and character sets have them.
                Ok(None) => {}
                Err(error) => refused = Some((from + at as u64, error)),
            }
        }
    }
    Err(Error::NoKernel(match refused {
        Some((at, error)) => format!("what looks like a kernel's symbols at {at:#x} does not hold: {error}"),
        None => "no kernel's table of symbols is in the machine's memory: it runs another system, or has not started one yet".into(),
    }))
}

fn find<'a>(within: &'a [u8], wanted: &'a [u8]) -> impl Iterator<Item = usize> + 'a {
    // Most of memory is zeros or has no `0\01`: the first two bytes sort out
    // nearly all of it.
    within.windows(wanted.len()).enumerate().filter(move |(_, bytes)| bytes[0] == wanted[0] && *bytes == wanted).map(|(at, _)| at)
}

fn invalid(what: impl Into<String>) -> Error {
    Error::Invalid(what.into())
}

/// Bytes at any offset of the memory laid end to end.
fn bytes(source: &mut dyn PhysMem, from: u64, count: usize) -> Result<Vec<u8>> {
    let first = from & !(PAGE - 1);
    let end = from.checked_add(count as u64).filter(|end| *end <= source.size()).ok_or_else(|| invalid("a table goes on past the end of memory"))?;
    let mut pages = vec![0; ((end - first).div_ceil(PAGE) * PAGE) as usize];
    source.pages(first, &mut pages)?;
    pages.drain(..(from - first) as usize);
    pages.truncate(count);
    Ok(pages)
}

fn u32s(bytes: &[u8]) -> Vec<u32> {
    bytes.as_chunks().0.iter().map(|four| u32::from_le_bytes(*four)).collect()
}

/// `digits` is where the token for `0` is.
fn tables(source: &mut dyn PhysMem, digits: u64) -> Result<Option<Found>> {
    // The tokens from `0` on, and the index after them.
    let most = (32 << 10).min((source.size() - digits) as usize);
    let after = bytes(source, digits, most)?;
    let mut starts = Vec::with_capacity(256 - DIGIT);
    let mut at = 0;
    for _ in DIGIT..256 {
        starts.push(at);
        let Some(end) = after[at..].iter().position(|byte| *byte == 0) else { return Ok(None) };
        at += end + 1;
    }
    // The index says where each token begins, and so where the first does.
    let index = [4, 8]
        .into_iter()
        .find_map(|align: u64| {
            let index_at = (digits + at as u64).next_multiple_of(align) - digits;
            let index = after.get(index_at as usize..index_at as usize + 512)?;
            let index: Vec<usize> = index.as_chunks().0.iter().map(|two| u16::from_le_bytes(*two).into()).collect();
            let before = index[DIGIT];
            let holds = index[0] == 0 && index.is_sorted() && starts.iter().zip(&index[DIGIT..]).all(|(start, at)| start + before == *at);
            holds.then_some((digits + index_at, before))
        });
    let Some((index_at, before)) = index else { return Ok(None) };
    let table_at = digits.checked_sub(before as u64).ok_or_else(|| invalid("the tokens begin before memory does"))?;
    let tokens = bytes(source, table_at, before + at)?;
    let tokens: Vec<&[u8]> = tokens.split(|byte| *byte == 0).take(256).collect();

    let (names, count) = names(source, table_at)?;
    // The addresses, one for each name, right after the index.
    let offsets_at = index_at + 512;
    let places = [4, 8]
        .into_iter()
        .find_map(|align: u64| {
            let at = offsets_at.next_multiple_of(align);
            let raw = u32s(&bytes(source, at, count * 4).ok()?);
            // Each is from its own place, or all are from one base.
            let own: Vec<i64> = raw.iter().enumerate().map(|(n, value)| at as i64 + n as i64 * 4 + i64::from(*value as i32)).collect();
            let based: Vec<i64> = raw.iter().map(|value| i64::from(*value)).collect();
            // Until 6.14 those of each processor's own data are numbers of
            // their own, and all others count down from one before the base.
            let split: Vec<i64> = raw.iter().map(|value| *value as i32).map(|value| if value < 0 { -1 - i64::from(value) } else { EACH_PROCESSOR + i64::from(value) }).collect();
            [own, based, split].into_iter().find(|places| places.is_sorted())
        })
        .ok_or_else(|| invalid("the symbols' addresses are not in order"))?;

    let mut found: BTreeMap<&str, Option<i64>> = BTreeMap::new();
    let extra = ["__start_BTF", "__stop_BTF"];
    let mut at = 0;
    let mut name = Vec::new();
    for place in &places {
        let (length, skip) = length(&names[at..]).ok_or_else(|| invalid("a symbol's name does not end"))?;
        name.clear();
        for token in names.get(at + skip..at + skip + length).ok_or_else(|| invalid("a symbol's name does not end"))? {
            name.extend_from_slice(tokens[usize::from(*token)]);
        }
        at += skip + length;
        // The first letter is the kind of the symbol.
        let Some(name) = name.get(1..) else { continue };
        if let Some(wanted) = SYMBOLS.iter().chain(&extra).find(|wanted| wanted.as_bytes() == name) {
            // One name for two places says nothing.
            found.entry(wanted).and_modify(|other| *other = other.filter(|other| other == place)).or_insert(Some(*place));
        }
    }
    let symbol = |name: &str| found.get(name).copied().flatten().ok_or_else(|| invalid(format!("the kernel has no symbol {name}, or several")));
    let first = symbol("_text")?;
    let inside = |name: &str| -> Result<u64> {
        u64::try_from(symbol(name)? - first).ok().filter(|at| *at < 1 << 30).ok_or_else(|| invalid(format!("{name} is outside the kernel")))
    };
    // Where the image begins. An entry that counts from its own place says so
    // itself; with a base, the banner has to be looked for.
    let banner = |source: &mut dyn PhysMem, text: u64| -> Result<String> {
        let said = bytes(source, text + inside("linux_banner")?, 512)?;
        let said = said.split(|byte| *byte == 0).next().unwrap_or_default();
        let said = std::str::from_utf8(said).map_err(|_| invalid("the banner is not text"))?;
        if said.starts_with("Linux version ") { Ok(said.to_owned()) } else { Err(invalid("the banner is not where the symbols say")) }
    };
    let text = if let Some(text) = u64::try_from(first).ok().filter(|text| *text != 0 && banner(source, *text).is_ok()) {
        text
    } else {
        // The image is at most this long, and begins on a step of 2 MiB.
        let step = 2 << 20;
        let last = table_at / step * step;
        (0..512).filter_map(|n| last.checked_sub(n * step)).find(|text| banner(source, *text).is_ok()).ok_or_else(|| invalid("the kernel's banner is not found"))?
    };
    let banner = banner(source, text)?;
    let (from, to) = (inside("__start_BTF")?, inside("__stop_BTF")?);
    let size = to.checked_sub(from).filter(|size| *size < MOST_BTF).ok_or_else(|| invalid("the table of types has no sensible size"))?;
    let types = btf::types(&bytes(source, text + from, size as usize)?, TYPES)?;
    let symbols = SYMBOLS.iter().filter_map(|name| Some(((*name).to_owned(), Hex(LINKED + inside(name).ok()?)))).collect();
    let source = "the symbols and types the kernel itself carries in memory".to_owned();
    Ok(Some(Found { profile: Profile { banner, image_sha256: String::new(), source, symbols, types }, text: gpa_of(text), symbols: count }))
}

/// How long the next name is, and in how many bytes that is said.
fn length(names: &[u8]) -> Option<(usize, usize)> {
    match names {
        [short, ..] if short & 0x80 == 0 => Some(((*short).into(), 1)),
        [low, high, ..] => Some((usize::from(low & 0x7f) | usize::from(*high) << 7, 2)),
        _ => None,
    }
}

/// The names, which lie before the markers, which lie before the tokens. They
/// have to be found backwards: the last marker says how long they are but for
/// the last 256 names.
fn names(source: &mut dyn PhysMem, table_at: u64) -> Result<(Vec<u8>, usize)> {
    let most = (table_at as usize).min(MOST_NAMES);
    let before = bytes(source, table_at - most as u64, most)?;
    let last_four = |end: usize| -> Option<u32> { Some(u32::from_le_bytes(before.get(end.checked_sub(4)?..end)?.try_into().ok()?)) };
    // The markers grow from 0. The tables start on multiples of 4 or 8.
    let mut end = most;
    if last_four(end) == Some(0) {
        end -= 4;
    }
    let mut markers = Vec::new();
    let mut at = end;
    loop {
        let marker = last_four(at).ok_or_else(|| invalid("the markers do not begin"))?;
        if markers.last().is_some_and(|after| marker >= *after) || markers.len() > MOST_SYMBOLS / 256 {
            return Err(invalid("the markers are not in order"));
        }
        markers.push(marker);
        at -= 4;
        if marker == 0 {
            break;
        }
    }
    markers.reverse();
    let last = *markers.last().unwrap_or(&0) as usize;
    let blocks = markers.len();
    // The number of names comes right before them; a name takes no more than
    // 130 bytes on average in any block.
    for back in (last.next_multiple_of(4)..=last + 256 * 130 + 8).step_by(4) {
        let Some(start) = at.checked_sub(back) else { break };
        for number_at in [start.checked_sub(4), start.checked_sub(8)].into_iter().flatten() {
            let Some(count) = last_four(number_at + 4) else { continue };
            let count = count as usize;
            if count > (blocks - 1) * 256 && count <= blocks * 256 && holds(&before[start..at], &markers, count) {
                return Ok((before[start..at].to_vec(), count));
            }
        }
    }
    Err(invalid("the symbols' names do not fit their markers"))
}

/// Whether there are `count` names, each 256th where its marker says, and
/// nothing but padding after them.
fn holds(names: &[u8], markers: &[u32], count: usize) -> bool {
    let mut at = 0;
    for n in 0..count {
        if n % 256 == 0 && markers[n / 256] as usize != at {
            return false;
        }
        match names.get(at..).and_then(length) {
            Some((length, skip)) if length > 0 => at += length + skip,
            _ => return false,
        }
    }
    at <= names.len() && names.len() - at < 8 && names[at..].iter().all(|byte| *byte == 0)
}
