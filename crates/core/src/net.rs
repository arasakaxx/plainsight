//! Listening TCP sockets and bound UDP ones, in every network namespace, and
//! the processes that have them open.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use serde::{Deserialize, Serialize};

use crate::kernel::Kernel;
use crate::tasks::{Process, list};
use crate::{Error, Result};

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Socket {
    pub protocol: Protocol,
    pub address: IpAddr,
    pub port: u16,
    /// Whom a UDP socket was connected to, if it was.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peer: Option<(IpAddr, u16)>,
    /// The inode number of its network namespace, as /proc/PID/ns/net says it.
    pub namespace: u32,
    pub uid: u32,
    /// The processes that have it open, by their ids in the kernel's first
    /// namespace.
    pub pids: Vec<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Protocol {
    Tcp,
    Udp,
}

const INET: u16 = 2;
const INET6: u16 = 10;
const LISTEN: u8 = 10;
/// The most buckets a table of sockets is believed to have.
const MOST_BUCKETS: u64 = 1 << 20;
/// The most sockets one bucket, and all of them, are believed to hold.
const MOST_SOCKETS: usize = 1 << 20;
/// The most files a process is believed to have room for (`fs.nr_open`).
const MOST_FILES: u32 = 1 << 20;

pub fn sockets(kernel: &Kernel, processes: &[Process], doubts: &mut Vec<String>) -> Result<Vec<Socket>> {
    let mut namespaces = BTreeMap::new();
    let (mut tcp, mut udp) = (HashSet::new(), HashSet::new());
    let link = kernel.field("net", "list")?;
    for entry in list(kernel, kernel.symbol("net_namespace_list")?, "the list of network namespaces", doubts) {
        let net = entry.wrapping_sub(link);
        let ipv4 = net.wrapping_add(kernel.field("net", "ipv4")?);
        let read = (|| {
            let number = kernel.u32(net.wrapping_add(kernel.field("net", "ns")?).wrapping_add(kernel.field("ns_common", "inum")?))?;
            let death = ipv4.wrapping_add(kernel.field("netns_ipv4", "tcp_death_row")?);
            tcp.insert(kernel.u64_at(death, "inet_timewait_death_row", "hashinfo")?);
            udp.insert(kernel.u64_at(ipv4, "netns_ipv4", "udp_table")?);
            Ok(number)
        })();
        match read {
            Ok(number) => {
                namespaces.insert(net, number);
            }
            Err(error) => note(error, doubts, &format!("the network namespace at {net:#x}"))?,
        }
    }
    // Most namespaces share one table, some have their own.
    let mut found = HashMap::new();
    for table in tcp {
        let read = listening(kernel, table, &mut found, doubts);
        read.or_else(|error| note(error, doubts, "the table of listening sockets"))?;
    }
    for table in udp {
        let read = bound(kernel, table, &mut found, doubts);
        read.or_else(|error| note(error, doubts, "the table of UDP sockets"))?;
    }
    let mut open = owners(kernel, processes, &found, doubts)?;
    let mut sockets = Vec::new();
    for (at, protocol) in found {
        match socket(kernel, at, protocol, &namespaces, open.remove(&at).unwrap_or_default()) {
            Ok(Some(socket)) => sockets.push(socket),
            Ok(None) => {}
            Err(error) => note(error, doubts, &format!("the socket at {at:#x}"))?,
        }
    }
    sockets.sort();
    Ok(sockets)
}

/// What stops a whole walk goes on up; anything else is a doubt.
fn note(error: Error, doubts: &mut Vec<String>, what: &str) -> Result<()> {
    match error {
        Error::Budget { .. } | Error::Source(_) | Error::Profile(_) => Err(error),
        other => {
            doubts.push(format!("{what} cannot be read: {other}"));
            Ok(())
        }
    }
}

fn listening(kernel: &Kernel, table: u64, found: &mut HashMap<u64, Protocol>, doubts: &mut Vec<String>) -> Result<()> {
    let buckets = kernel.u64_at(table, "inet_hashinfo", "lhash2")?;
    let count = u64::from(kernel.u32_at(table, "inet_hashinfo", "lhash2_mask")?) + 1;
    let head = kernel.field("inet_listen_hashbucket", "nulls_head")?;
    let node = kernel.field("sock", "__sk_common")? + kernel.field("sock_common", "skc_nulls_node")?;
    each(kernel, buckets, count, kernel.size("inet_listen_hashbucket")?, head, node, Protocol::Tcp, found, doubts)
}

fn bound(kernel: &Kernel, table: u64, found: &mut HashMap<u64, Protocol>, doubts: &mut Vec<String>) -> Result<()> {
    let buckets = kernel.u64_at(table, "udp_table", "hash")?;
    let count = u64::from(kernel.u32_at(table, "udp_table", "mask")?) + 1;
    let head = kernel.field("udp_hslot", "head")?;
    let node = kernel.field("sock", "__sk_common")? + kernel.field("sock_common", "skc_node")?;
    each(kernel, buckets, count, kernel.size("udp_hslot")?, head, node, Protocol::Udp, found, doubts)
}

/// Walks the chain of each bucket. A chain ends with zero, or, where the
/// kernel marks which chain it was, with an odd number.
#[allow(clippy::too_many_arguments)]
fn each(
    kernel: &Kernel,
    buckets: u64,
    count: u64,
    size: u64,
    head: u64,
    node: u64,
    protocol: Protocol,
    found: &mut HashMap<u64, Protocol>,
    doubts: &mut Vec<String>,
) -> Result<()> {
    if !count.is_power_of_two() || count > MOST_BUCKETS {
        return Err(Error::Invalid(format!("it would have {count} buckets")));
    }
    for bucket in 0..count {
        let mut from = buckets.wrapping_add(bucket * size).wrapping_add(head);
        let walked = loop {
            let next = kernel.u64(from)?;
            if next == 0 || next & 1 == 1 {
                break Ok(());
            }
            // Each entry points back to whatever points to it.
            match kernel.u64(next.wrapping_add(8)) {
                Ok(back) if back == from => {}
                Ok(_) => break Err(Error::Invalid(format!("the socket at {next:#x} does not point back"))),
                Err(error) => break Err(error),
            }
            if found.len() >= MOST_SOCKETS || found.insert(next.wrapping_sub(node), protocol).is_some() {
                break Err(Error::Invalid("the chain does not end".into()));
            }
            from = next;
        };
        walked.or_else(|error| note(error, doubts, &format!("bucket {bucket} of the {protocol:?} sockets")))?;
    }
    Ok(())
}

fn socket(kernel: &Kernel, at: u64, protocol: Protocol, namespaces: &BTreeMap<u64, u32>, mut pids: Vec<u32>) -> Result<Option<Socket>> {
    let common = at.wrapping_add(kernel.field("sock", "__sk_common")?);
    let place = |name: &str| -> Result<u64> { Ok(common.wrapping_add(kernel.field("sock_common", name)?)) };
    let [state] = kernel.bytes(place("skc_state")?)?;
    if protocol == Protocol::Tcp && state != LISTEN {
        return Err(Error::Invalid(format!("it is among those that listen, in state {state}")));
    }
    let port = u16::from_le_bytes(kernel.bytes(place("skc_num")?)?);
    if port == 0 {
        return Ok(None);
    }
    let family = u16::from_le_bytes(kernel.bytes(place("skc_family")?)?);
    let address = |four: &str, six: &str| -> Result<IpAddr> {
        match family {
            INET => Ok(Ipv4Addr::from(kernel.bytes::<4>(place(four)?)?).into()),
            INET6 => Ok(Ipv6Addr::from(kernel.bytes::<16>(place(six)?)?).into()),
            other => Err(Error::Invalid(format!("its address family is {other}"))),
        }
    };
    let net = kernel.u64(place("skc_net")?)?;
    let namespace = *namespaces.get(&net).ok_or_else(|| Error::Invalid("it is of no network namespace".into()))?;
    let peer_port = u16::from_be_bytes(kernel.bytes(place("skc_dport")?)?);
    pids.sort_unstable();
    pids.dedup();
    Ok(Some(Socket {
        protocol,
        address: address("skc_rcv_saddr", "skc_v6_rcv_saddr")?,
        port,
        peer: if peer_port == 0 { None } else { Some((address("skc_daddr", "skc_v6_daddr")?, peer_port)) },
        namespace,
        uid: kernel.u32(at.wrapping_add(kernel.field("sock", "sk_uid")?))?,
        pids,
    }))
}

/// Which processes have which of the sockets open.
fn owners(kernel: &Kernel, processes: &[Process], sockets: &HashMap<u64, Protocol>, doubts: &mut Vec<String>) -> Result<HashMap<u64, Vec<u32>>> {
    let mut open: HashMap<u64, Vec<u32>> = HashMap::new();
    if sockets.is_empty() {
        return Ok(open);
    }
    let operations = kernel.symbol("socket_file_ops")?;
    for process in processes.iter().filter(|process| !process.kernel_thread) {
        let read = (|| {
            let files = kernel.u64_at(process.task, "task_struct", "files")?;
            if files == 0 {
                // It has ended, and only waits for its parent to ask.
                return Ok(());
            }
            let table = kernel.u64_at(files, "files_struct", "fdt")?;
            let room = kernel.u32_at(table, "fdtable", "max_fds")?;
            if room > MOST_FILES {
                return Err(Error::Invalid(format!("it would have room for {room} files")));
            }
            let mut slots = vec![0; room as usize * 8];
            kernel.read(kernel.u64_at(table, "fdtable", "fd")?, &mut slots)?;
            for file in slots.as_chunks().0.iter().map(|slot| u64::from_le_bytes(*slot)).filter(|file| *file != 0) {
                if kernel.u64_at(file, "file", "f_op")? != operations {
                    continue;
                }
                let sock = kernel.u64_at(kernel.u64_at(file, "file", "private_data")?, "socket", "sk")?;
                if sockets.contains_key(&sock) {
                    open.entry(sock).or_default().push(process.pid);
                }
            }
            Ok(())
        })();
        read.or_else(|error| note(error, doubts, &format!("the open files of {}", process.pid)))?;
    }
    Ok(open)
}
