//! What people see.

use std::collections::BTreeMap;

use plainsight_core::modules::Module;
use plainsight_core::net::{Protocol, Socket};
use plainsight_core::snapshot::{Difference, Snapshot};
use plainsight_core::tasks::Process;

use crate::read::How;

/// A name as the guest wrote it, with nothing that would move the cursor.
pub fn plain(name: &str) -> String {
    name.chars().map(|c| if c.is_control() { '\u{fffd}' } else { c }).collect()
}

/// The command line as one line, in the kernel's own marks where it is not
/// whole: `...` where the view or the reading stopped.
fn command(process: &Process, whole: bool) -> String {
    const MOST: usize = 72;
    let command = &process.command;
    if command.unreadable.is_some() {
        return format!("{} (its command line is not in memory)", plain(&process.name));
    }
    let line = plain(&command.arguments.iter().map(|one| if one.is_empty() { "''" } else { one }).collect::<Vec<_>>().join(" ").replace(['\n', '\t'], " "));
    if !whole && line.chars().count() > MOST {
        return line.chars().take(MOST).collect::<String>() + "...";
    }
    if command.cut { line + "..." } else { line }
}

/// The processes to list and how many are left out: with `no_kernel`, those
/// the kernel marks as its own threads (PF_KTHREAD). Their names do not
/// count, as any process can call itself `[kworker/0:0]`.
pub fn shown(all: &[Process], no_kernel: bool) -> (Vec<&Process>, usize) {
    let shown: Vec<&Process> = all.iter().filter(|process| !(no_kernel && process.kernel_thread)).collect();
    let left_out = all.len() - shown.len();
    (shown, left_out)
}

pub fn count(shown: usize, left_out: usize) -> String {
    match left_out {
        0 => format!("{shown} processes"),
        _ => format!("{shown} processes, and {left_out} kernel threads left out"),
    }
}

pub fn processes(all: &[&Process], threads: bool, whole: bool) {
    println!("{:>7} {:>7} {:>7} {:>6} S {:>4} {:<15} COMMAND", "PID", "INSIDE", "PARENT", "UID", "THR", "NAME");
    for process in all {
        let inside = if process.depth == 0 { "-".into() } else { process.inner_pid.to_string() };
        let name = plain(&process.name);
        let name = if process.kernel_thread { format!("[{name}]") } else { name };
        let (pid, parent, uid, state, count) = (process.pid, process.parent, process.uid, process.state.letter(), process.threads.len());
        println!("{pid:>7} {inside:>7} {parent:>7} {uid:>6} {state} {count:>4} {name:<15} {}", command(process, whole));
        for thread in process.threads.iter().filter(|thread| threads && thread.tid != process.pid) {
            let (tid, inner, state) = (thread.tid, thread.inner_tid, thread.state.letter());
            println!("{tid:>7} {inner:>7} {:>7} {:>6} {state} {:>4} {}", "", "", "", plain(&thread.name));
        }
    }
}

fn place(socket: &Socket) -> String {
    let protocol = match socket.protocol {
        Protocol::Tcp => "tcp",
        Protocol::Udp => "udp",
    };
    let at = std::net::SocketAddr::new(socket.address, socket.port);
    match socket.peer {
        Some((address, port)) => format!("{protocol} {at} to {}", std::net::SocketAddr::new(address, port)),
        None => format!("{protocol} {at}"),
    }
}

fn who(socket: &Socket, names: &BTreeMap<u32, &str>) -> String {
    let all: Vec<String> = socket.pids.iter().map(|pid| format!("{} ({pid})", plain(names.get(pid).unwrap_or(&"?")))).collect();
    if all.is_empty() { "no process".into() } else { all.join(", ") }
}

fn names(of: &Snapshot) -> BTreeMap<u32, &str> {
    of.processes.iter().map(|process| (process.pid, process.name.as_str())).collect()
}

pub fn sockets(of: &Snapshot) {
    println!("{:<4} {:<40} {:>6} {:>10} PROCESS", "", "ADDRESS", "UID", "NAMESPACE");
    for socket in &of.sockets {
        let place = place(socket);
        let (protocol, at) = place.split_once(' ').unwrap_or_default();
        println!("{protocol:<4} {at:<40} {:>6} {:>10} {}", socket.uid, socket.namespace, who(socket, &names(of)));
    }
}

pub fn modules(all: &[Module]) {
    println!("{:<24} {:>9} {:>5}", "MODULE", "SIZE", "USED");
    for module in all {
        println!("{:<24} {:>9} {:>5}{}", plain(&module.name), module.size, module.used, if module.live { "" } else { " not live" });
    }
}

pub fn doubts(all: &[String]) {
    for doubt in all {
        println!("DOUBT: {}", plain(doubt));
    }
}

pub fn difference(found: &Difference, before: &Snapshot, now: &Snapshot) {
    let process = |sign: char, one: &Process, more: &str| {
        let inside = if one.depth == 0 { String::new() } else { format!(", {} inside", one.inner_pid) };
        println!("    {sign} process {}{inside}: {}{more}", one.pid, plain(&one.name));
    };
    found.started.iter().for_each(|one| process('+', one, ""));
    found.ended.iter().for_each(|one| process('-', one, ""));
    found.renamed.iter().for_each(|(old, one)| process('~', one, &format!(", was {}", plain(old))));
    found.opened.iter().for_each(|one| println!("    + {}: {}", place(one), who(one, &names(now))));
    found.closed.iter().for_each(|one| println!("    - {}: {}", place(one), who(one, &names(before))));
    found.loaded.iter().for_each(|one| println!("    + module {}", plain(&one.name)));
    found.unloaded.iter().for_each(|one| println!("    - module {}", plain(&one.name)));
    if found.is_empty() {
        println!("    the same");
    }
}

pub fn how(how: &How) -> String {
    let held = how.held_ms.map(|ms| format!(", held still for {ms:.0} ms")).unwrap_or_default();
    let walks = how.walks.as_ref().map(|all| format!(", {} times over, {} in doubt, {}", all.walks, all.in_doubt, if all.agreed { "the last two the same" } else { "no two the same" })).unwrap_or_default();
    let tables = how.own_tables.as_ref().map(|own| format!("; its own {} symbols and types found in {:.0} ms", own.symbols, own.found_ms)).unwrap_or_default();
    format!(
        "{}{held}{walks}; {} pages in {:.1} ms; {}, {} levels of page tables, at {:#x}, slid by {:#x}{tables}",
        how.state, how.pages_read, how.read_ms, how.kernel, how.levels, how.kernel_at, how.slid_by
    )
}

/// `2026-12-26 03:04:05Z`, by the civil calendar.
pub fn moment(seconds: u64) -> String {
    let (days, rest) = (seconds as i64 / 86400, seconds % 86400);
    let shifted = days + 719_468;
    let (era, of_era) = (shifted.div_euclid(146_097), shifted.rem_euclid(146_097));
    let year = (of_era - of_era / 1460 + of_era / 36524 - of_era / 146_096) / 365;
    let of_year = of_era - (365 * year + year / 4 - year / 100);
    let shifted_month = (5 * of_year + 2) / 153;
    let day = of_year - (153 * shifted_month + 2) / 5 + 1;
    let month = if shifted_month < 10 { shifted_month + 3 } else { shifted_month - 9 };
    let year = year + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02} {:02}:{:02}:{:02}Z", rest / 3600, rest / 60 % 60, rest % 60)
}

#[cfg(test)]
mod tests {
    use plainsight_core::tasks::{Process, State};

    fn process(pid: u32, name: &str, kernel_thread: bool) -> Process {
        Process { pid, inner_pid: pid, depth: 0, namespace: 0, parent: 0, uid: 0, state: State::Sleeping, kernel_thread, started: 0, name: name.into(), command: Default::default(), threads: Vec::new(), task: 0 }
    }

    #[test]
    fn only_what_the_kernel_marks_as_its_own_is_left_out() {
        let all = [process(1, "init", false), process(2, "kthreadd", true), process(3, "[kworker/0:0]", false), process(4, "nc", true)];
        let (shown, left_out) = super::shown(&all, true);
        assert_eq!((shown.iter().map(|one| one.pid).collect::<Vec<_>>(), left_out), (vec![1, 3], 2));
        assert_eq!(super::count(shown.len(), left_out), "2 processes, and 2 kernel threads left out");
        let (shown, left_out) = super::shown(&all, false);
        assert_eq!((shown.len(), left_out), (4, 0));
        assert_eq!(super::count(shown.len(), left_out), "4 processes");
    }

    #[test]
    fn moments_are_as_date_says_them() {
        for (seconds, text) in [(0, "1970-01-01 00:00:00Z"), (951_782_400, "2000-02-29 00:00:00Z"), (1_798_205_428, "2026-12-25 13:30:28Z"), (1_798_761_600, "2027-01-01 00:00:00Z")] {
            assert_eq!(super::moment(seconds), text);
        }
    }

    #[test]
    fn a_name_cannot_move_the_cursor() {
        assert_eq!(super::plain("a\x1b[2Jb\n"), "a\u{fffd}[2Jb\u{fffd}");
    }
}
