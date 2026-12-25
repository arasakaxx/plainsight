//! `plainsight-profile VMLINUX SYMBOLS-FROM IMAGE-SHA256 SOURCE` prints the
//! profile of the kernel: types from the DWARF of VMLINUX, symbols and the
//! banner from SYMBOLS-FROM (a vmlinux without DWARF, whose addresses are
//! those of the image that is shipped).

use std::collections::BTreeMap;
use std::error::Error;
use std::fs::File;

use gimli::{AttributeValue, EndianSlice, LittleEndian};
use object::{Object, ObjectSection, ObjectSymbol};
use plainsight_core::profile::{Hex, Profile, Type};

const SYMBOLS: &[&str] = &[
    "_text", "_end", "linux_banner", "phys_base", "init_top_pgt", "pgdir_shift", "page_offset_base", "vmalloc_base",
    "vmemmap_base", "init_task", "init_pid_ns", "init_net", "net_namespace_list", "tcp_hashinfo", "udp_table", "modules",
    "init_uts_ns", "__per_cpu_offset", "saved_command_line", "socket_file_ops",
];

const TYPES: &[(&str, &[&str])] = &[
    ("task_struct", &[
        "__state", "flags", "tasks", "mm", "active_mm", "exit_state", "pid", "tgid", "real_parent", "parent", "group_leader",
        "thread_pid", "thread_node", "start_time", "start_boottime", "real_cred", "cred", "comm", "files", "nsproxy", "signal",
    ]),
    ("signal_struct", &["thread_head", "nr_threads"]),
    ("list_head", &["next", "prev"]),
    ("hlist_head", &["first"]),
    ("hlist_node", &["next", "pprev"]),
    ("hlist_nulls_head", &["first"]),
    ("hlist_nulls_node", &["next", "pprev"]),
    ("pid", &["level", "numbers"]),
    ("upid", &["nr", "ns"]),
    ("pid_namespace", &["idr", "level", "child_reaper", "ns"]),
    ("cred", &["uid", "gid", "euid", "egid"]),
    ("mm_struct", &["pgd", "arg_start", "arg_end", "exe_file", "mm_count", "mm_users"]),
    ("files_struct", &["fdt"]),
    ("fdtable", &["max_fds", "fd"]),
    ("file", &["f_inode", "f_op", "private_data", "f_path"]),
    ("path", &["dentry", "mnt"]),
    ("dentry", &["d_name", "d_parent", "d_inode"]),
    ("qstr", &["name", "len"]),
    ("inode", &["i_ino", "i_mode"]),
    ("socket", &["sk", "state", "type", "file"]),
    ("nsproxy", &["net_ns", "pid_ns_for_children", "uts_ns", "mnt_ns"]),
    ("net", &["list", "ns", "ipv4"]),
    ("ns_common", &["inum"]),
    ("netns_ipv4", &["tcp_death_row", "udp_table"]),
    ("inet_timewait_death_row", &["hashinfo"]),
    ("inet_hashinfo", &["ehash", "ehash_mask", "lhash2", "lhash2_mask"]),
    ("inet_listen_hashbucket", &["nulls_head"]),
    ("inet_ehash_bucket", &["chain"]),
    ("udp_table", &["hash", "mask"]),
    ("udp_hslot", &["head", "nulls_head", "count"]),
    ("sock", &["__sk_common", "sk_protocol", "sk_type", "sk_socket", "sk_uid"]),
    ("sock_common", &[
        "skc_daddr", "skc_rcv_saddr", "skc_dport", "skc_num", "skc_family", "skc_state", "skc_net", "skc_nulls_node", "skc_node",
        "skc_v6_daddr", "skc_v6_rcv_saddr", "skc_refcnt",
    ]),
    ("module", &["state", "list", "name", "mem", "refcnt"]),
    ("module_memory", &["base", "size"]),
    ("idr", &["idr_rt", "idr_base", "idr_next"]),
    ("xarray", &["xa_head"]),
    ("xa_node", &["shift", "slots"]),
];

type R<'a> = EndianSlice<'a, LittleEndian>;

fn main() -> Result<(), Box<dyn Error>> {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let [dwarf, shipped, image_sha256, source] = arguments.as_slice() else {
        return Err("usage: plainsight-profile VMLINUX-WITH-DWARF VMLINUX IMAGE-SHA256 SOURCE".into());
    };
    // SAFETY: the files are the caller's own build and are not changed meanwhile.
    let (dwarf, shipped) = unsafe { (memmap2::Mmap::map(&File::open(dwarf)?)?, memmap2::Mmap::map(&File::open(shipped)?)?) };
    let types = types(&object::File::parse(&*dwarf)?)?;
    let shipped = object::File::parse(&*shipped)?;
    let mut symbols = BTreeMap::new();
    for symbol in shipped.symbols() {
        if let Ok(name) = symbol.name()
            && SYMBOLS.contains(&name)
            && symbols.insert(name.to_owned(), Hex(symbol.address())).is_some_and(|other| other.0 != symbol.address())
        {
            return Err(format!("two symbols are called {name}").into());
        }
    }
    for name in SYMBOLS {
        if !symbols.contains_key(*name) {
            eprintln!("no symbol {name}");
        }
    }
    let at = symbols["linux_banner"].0;
    let section = shipped
        .sections()
        .find(|section| section.address() <= at && at < section.address() + section.size())
        .ok_or("the banner is in no section")?;
    let data = &section.data()?[(at - section.address()) as usize..];
    let banner = String::from_utf8(data[..data.iter().position(|b| *b == 0).ok_or("the banner does not end")?].to_vec())?;
    let profile = Profile { banner, image_sha256: image_sha256.clone(), source: source.clone(), symbols, types };
    println!("{}", serde_json::to_string_pretty(&profile)?);
    Ok(())
}

fn types(file: &object::File) -> Result<BTreeMap<String, Type>, Box<dyn Error>> {
    let sections = gimli::DwarfSections::load(|id| -> Result<_, Box<dyn Error>> {
        Ok(match file.section_by_name(id.name()) {
            Some(section) => section.data()?,
            None => &[],
        })
    })?;
    let dwarf = sections.borrow(|data| EndianSlice::new(data, LittleEndian));
    let mut found: BTreeMap<String, Type> = BTreeMap::new();
    let mut units = dwarf.units();
    while let Some(header) = units.next()? {
        let unit = dwarf.unit(header)?;
        let mut entries = unit.entries();
        while let Some((_, entry)) = entries.next_dfs()? {
            if entry.tag() != gimli::DW_TAG_structure_type || entry.attr_value(gimli::DW_AT_declaration)?.is_some() {
                continue;
            }
            let Some(name) = name(&dwarf, &unit, entry)? else { continue };
            let Some((_, wanted)) = TYPES.iter().find(|(wanted, _)| *wanted == name) else { continue };
            let size = entry.attr_value(gimli::DW_AT_byte_size)?.and_then(|v| v.udata_value()).ok_or("a type has no size")?;
            let mut fields = BTreeMap::new();
            members(&dwarf, &unit, entry.offset(), 0, &mut fields)?;
            fields.retain(|field, _| wanted.contains(&field.as_str()));
            for field in *wanted {
                if !fields.contains_key(*field) && !found.contains_key(&name) {
                    eprintln!("no field {name}.{field}");
                }
            }
            let this = Type { size, fields };
            match found.get(&name) {
                // Another file of the kernel may have a structure of the same
                // name: the table would then depend on which came first.
                Some(other) if other.size != this.size || other.fields != this.fields => {
                    return Err(format!("the kernel has two different structures called {name}").into());
                }
                Some(_) => {}
                None => {
                    found.insert(name, this);
                }
            }
        }
    }
    for (name, _) in TYPES {
        if !found.contains_key(*name) {
            eprintln!("no type {name}");
        }
    }
    Ok(found)
}

fn name<'a>(
    dwarf: &gimli::Dwarf<R<'a>>,
    unit: &gimli::Unit<R<'a>>,
    entry: &gimli::DebuggingInformationEntry<R<'a>>,
) -> Result<Option<String>, Box<dyn Error>> {
    Ok(match entry.attr_value(gimli::DW_AT_name)? {
        Some(value) => Some(String::from_utf8_lossy(dwarf.attr_string(unit, value)?.slice()).into_owned()),
        None => None,
    })
}

/// The fields of a structure, those of the unnamed structures and unions in
/// it among them, as C has them.
fn members<'a>(
    dwarf: &gimli::Dwarf<R<'a>>,
    unit: &gimli::Unit<R<'a>>,
    at: gimli::UnitOffset,
    base: u64,
    into: &mut BTreeMap<String, u64>,
) -> Result<(), Box<dyn Error>> {
    let mut tree = unit.entries_tree(Some(at))?;
    let mut children = tree.root()?.children();
    let mut inside = Vec::new();
    while let Some(child) = children.next()? {
        let entry = child.entry();
        if entry.tag() != gimli::DW_TAG_member {
            continue;
        }
        let offset = match entry.attr_value(gimli::DW_AT_data_member_location)? {
            Some(value) => value.udata_value().ok_or("a field's place is not a number")?,
            None if entry.attr_value(gimli::DW_AT_data_bit_offset)?.is_some() => continue,
            None => 0,
        };
        match name(dwarf, unit, entry)? {
            Some(name) => {
                into.insert(name, base + offset);
            }
            None => {
                if let Some(AttributeValue::UnitRef(of)) = entry.attr_value(gimli::DW_AT_type)? {
                    inside.push((of, base + offset));
                }
            }
        }
    }
    for (of, base) in inside {
        members(dwarf, unit, of, base, into)?;
    }
    Ok(())
}
