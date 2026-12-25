//! What must be known of a kernel before its memory can be read: where its
//! symbols and its structures' fields are.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::{Error, Result};

/// The symbols a profile has.
pub const SYMBOLS: &[&str] = &[
    "_text", "_end", "linux_banner", "phys_base", "init_top_pgt", "pgdir_shift", "page_offset_base", "vmalloc_base",
    "vmemmap_base", "init_task", "init_pid_ns", "init_net", "net_namespace_list", "tcp_hashinfo", "udp_table", "modules",
    "init_uts_ns", "__per_cpu_offset", "saved_command_line", "socket_file_ops",
];

/// The structures a profile has, and the fields of each.
pub const TYPES: &[(&str, &[&str])] = &[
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
    ("pid", &["level", "numbers", "tasks"]),
    ("upid", &["nr", "ns"]),
    ("pid_namespace", &["idr", "level", "child_reaper", "ns"]),
    ("cred", &["uid", "gid", "euid", "egid"]),
    ("mm_struct", &["pgd", "arg_start", "arg_end", "env_end", "exe_file", "mm_count", "mm_users"]),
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

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Profile {
    /// What the kernel calls itself in `linux_banner`, whole.
    pub banner: String,
    /// The sha256 of the image virtax ships that this profile describes.
    pub image_sha256: String,
    /// How the numbers were got.
    pub source: String,
    /// Link-time addresses.
    pub symbols: BTreeMap<String, Hex>,
    /// Sizes and field offsets in bytes, by `struct` and then by field.
    pub types: BTreeMap<String, Type>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Type {
    pub size: u64,
    pub fields: BTreeMap<String, u64>,
}

/// An address, written in hexadecimal: JSON's numbers lose the low bits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hex(pub u64);

impl Serialize for Hex {
    fn serialize<S: serde::Serializer>(&self, to: S) -> std::result::Result<S::Ok, S::Error> {
        to.serialize_str(&format!("{:#x}", self.0))
    }
}

impl<'de> Deserialize<'de> for Hex {
    fn deserialize<D: serde::Deserializer<'de>>(from: D) -> std::result::Result<Self, D::Error> {
        let text = String::deserialize(from)?;
        text.strip_prefix("0x")
            .and_then(|digits| u64::from_str_radix(digits, 16).ok())
            .map(Self)
            .ok_or_else(|| serde::de::Error::custom("not a hexadecimal number"))
    }
}

impl Profile {
    pub fn parse(json: &str) -> Result<Self> {
        serde_json::from_str(json).map_err(|error| Error::Profile(format!("the profile cannot be read: {error}")))
    }

    pub fn symbol(&self, name: &str) -> Result<u64> {
        self.symbols.get(name).map(|at| at.0).ok_or_else(|| Error::Profile(format!("the profile has no symbol {name}")))
    }

    pub fn field(&self, of: &str, name: &str) -> Result<u64> {
        self.types
            .get(of)
            .and_then(|of| of.fields.get(name))
            .copied()
            .ok_or_else(|| Error::Profile(format!("the profile has no field {of}.{name}")))
    }
}
