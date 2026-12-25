//! The processes and their threads.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use crate::kernel::Kernel;
use crate::{Error, Result};

/// The most ids Linux gives out (`PID_MAX_LIMIT`), and so the most tasks.
const MOST_TASKS: usize = 4 << 20;
/// The deepest nesting of pid namespaces (`MAX_PID_NS_LEVEL`).
const DEEPEST: u32 = 32;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Process {
    /// Its id as the kernel's first namespace has it.
    pub pid: u32,
    /// Its id in the innermost namespace it is in: what it sees itself.
    pub inner_pid: u32,
    /// How deep that namespace is; 0 is the kernel's first.
    pub depth: u32,
    /// The inode number of that namespace, as /proc/PID/ns/pid says it.
    pub namespace: u32,
    pub parent: u32,
    pub uid: u32,
    pub state: State,
    pub kernel_thread: bool,
    /// When it began, in nanoseconds since the kernel did.
    pub started: u64,
    pub name: String,
    pub threads: Vec<Thread>,
    /// Where its task_struct is.
    #[serde(skip)]
    pub task: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Thread {
    pub tid: u32,
    pub inner_tid: u32,
    pub state: State,
    pub name: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Running,
    Sleeping,
    Waiting,
    Idle,
    Stopped,
    Traced,
    Zombie,
    Dead,
    Other,
}

impl State {
    /// As `ps` says it: `task_state_index` of the kernel's sched.h.
    fn of(state: u32, exit: u32) -> Self {
        const NOLOAD: u32 = 0x400;
        match state | exit {
            0 => Self::Running,
            all if all & 0x3 == 0x2 && state & NOLOAD != 0 => Self::Idle,
            all if all & 0x20 != 0 => Self::Zombie,
            all if all & 0x10 != 0 => Self::Dead,
            all if all & 0x8 != 0 => Self::Traced,
            all if all & 0x4 != 0 => Self::Stopped,
            all if all & 0x2 != 0 => Self::Waiting,
            all if all & 0x1 != 0 => Self::Sleeping,
            _ => Self::Other,
        }
    }

    pub fn letter(self) -> char {
        match self {
            Self::Running => 'R',
            Self::Sleeping => 'S',
            Self::Waiting => 'D',
            Self::Idle => 'I',
            Self::Stopped => 'T',
            Self::Traced => 't',
            Self::Zombie => 'Z',
            Self::Dead => 'X',
            Self::Other => '?',
        }
    }
}

/// Walks a circular list from its head, checking that each entry points back
/// to the one before it. A machine can be held still in the middle of a
/// change to the list: then the walk also goes backwards from the head, so
/// that what lies past the break is still found.
pub(crate) fn list(kernel: &Kernel, head: u64, what: &str, doubts: &mut Vec<String>) -> Vec<u64> {
    let mut seen = HashSet::from([head]);
    let mut entries = Vec::new();
    let Err(broken) = follow(kernel, head, 0, 8, &mut seen, &mut entries) else {
        return entries;
    };
    let mut back = Vec::new();
    let end = follow(kernel, head, 8, 0, &mut seen, &mut back);
    let also = end.err().map(|error| format!("; backwards: {error}")).unwrap_or_default();
    doubts.push(format!("{what}: {broken}{also}; {} found forwards and {} more backwards", entries.len(), back.len()));
    back.reverse();
    entries.extend(back);
    entries
}

fn follow(kernel: &Kernel, head: u64, on: u64, back: u64, seen: &mut HashSet<u64>, into: &mut Vec<u64>) -> Result<()> {
    let mut at = head;
    loop {
        let next = kernel.u64(at.wrapping_add(on))?;
        if kernel.u64(next.wrapping_add(back))? != at {
            return Err(Error::Invalid(format!("the entry at {next:#x} does not point back to the one at {at:#x}")));
        }
        if next == head {
            return Ok(());
        }
        if !seen.insert(next) {
            return Err(Error::Invalid(format!("the list comes back to {next:#x} and not to its head")));
        }
        if into.len() >= MOST_TASKS {
            return Err(Error::Invalid("more entries than there can be tasks".into()));
        }
        into.push(next);
        at = next;
    }
}

pub fn processes(kernel: &Kernel, doubts: &mut Vec<String>) -> Result<Vec<Process>> {
    let mut all = Vec::new();
    let tasks = kernel.field("task_struct", "tasks")?;
    let head = kernel.symbol("init_task")?.wrapping_add(tasks);
    for entry in list(kernel, head, "the list of processes", doubts) {
        let task = entry.wrapping_sub(tasks);
        match process(kernel, task, doubts) {
            Ok(process) => all.push(process),
            Err(error @ (Error::Budget { .. } | Error::Source(_) | Error::Profile(_))) => return Err(error),
            Err(error) => doubts.push(format!("the task at {task:#x} cannot be read: {error}")),
        }
    }
    all.sort_by_key(|process: &Process| process.pid);
    for pair in all.windows(2) {
        if pair[0].pid == pair[1].pid {
            doubts.push(format!("two processes have the id {}", pair[0].pid));
        }
    }
    Ok(all)
}

fn process(kernel: &Kernel, task: u64, doubts: &mut Vec<String>) -> Result<Process> {
    const KERNEL_THREAD: u32 = 0x0020_0000;
    let pid = kernel.u32_at(task, "task_struct", "tgid")?;
    let leader = thread(kernel, task)?;
    if leader.tid != pid {
        return Err(Error::Invalid(format!("its id is {} and its group's {pid}", leader.tid)));
    }
    let (inner_pid, depth, namespace) = inner(kernel, task)?;
    let parent = kernel.u64_at(task, "task_struct", "real_parent")?;
    let cred = kernel.u64_at(task, "task_struct", "real_cred")?;
    let signal = kernel.u64_at(task, "task_struct", "signal")?;
    let node = kernel.field("task_struct", "thread_node")?;
    let head = signal.wrapping_add(kernel.field("signal_struct", "thread_head")?);
    let mut threads = Vec::new();
    for entry in list(kernel, head, &format!("the threads of {pid}"), doubts) {
        match thread(kernel, entry.wrapping_sub(node)) {
            Ok(thread) => threads.push(thread),
            Err(error) => doubts.push(format!("a thread of {pid} cannot be read: {error}")),
        }
    }
    Ok(Process {
        pid,
        inner_pid,
        depth,
        namespace,
        parent: kernel.u32_at(parent, "task_struct", "tgid")?,
        uid: kernel.u32_at(cred, "cred", "uid")?,
        state: leader.state,
        kernel_thread: kernel.u32_at(task, "task_struct", "flags")? & KERNEL_THREAD != 0,
        started: kernel.u64_at(task, "task_struct", "start_boottime")?,
        name: leader.name,
        threads,
        task,
    })
}

fn thread(kernel: &Kernel, task: u64) -> Result<Thread> {
    let comm: [u8; 16] = kernel.bytes(task.wrapping_add(kernel.field("task_struct", "comm")?))?;
    Ok(Thread {
        tid: kernel.u32_at(task, "task_struct", "pid")?,
        inner_tid: inner(kernel, task)?.0,
        state: State::of(kernel.u32_at(task, "task_struct", "__state")?, kernel.u32_at(task, "task_struct", "exit_state")?),
        name: text(&comm),
    })
}

/// The words up to the first zero byte.
pub(crate) fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes.split(|byte| *byte == 0).next().unwrap_or_default()).into_owned()
}

/// The task's id in its innermost namespace, how deep that is, and its number.
fn inner(kernel: &Kernel, task: u64) -> Result<(u32, u32, u32)> {
    let pid = kernel.u64_at(task, "task_struct", "thread_pid")?;
    if pid == 0 {
        // A task that is gone but for its last references.
        return Ok((0, 0, 0));
    }
    let depth = kernel.u32_at(pid, "pid", "level")?;
    if depth > DEEPEST {
        return Err(Error::Invalid(format!("its namespaces would be {depth} deep")));
    }
    let numbers = pid.wrapping_add(kernel.field("pid", "numbers")?);
    let size = kernel.size("upid")?;
    let last = numbers.wrapping_add(u64::from(depth) * size);
    let own = kernel.u32_at(last, "upid", "nr")?;
    let namespace = kernel.u64_at(last, "upid", "ns")?;
    let number = kernel.u32(namespace.wrapping_add(kernel.field("pid_namespace", "ns")?).wrapping_add(kernel.field("ns_common", "inum")?))?;
    if kernel.u32(numbers.wrapping_add(kernel.field("upid", "nr")?))? != kernel.u32_at(task, "task_struct", "pid")? {
        return Err(Error::Invalid("its ids disagree".into()));
    }
    Ok((own, depth, number))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mem::{Flat, Memory};
    use crate::paging::Levels;
    use crate::profile::Profile;
    use std::io::Cursor;

    #[test]
    fn states_are_the_ones_ps_says() {
        for (state, exit, letter) in
            [(0, 0, 'R'), (1, 0, 'S'), (2, 0, 'D'), (0x402, 0, 'I'), (4, 0, 'T'), (8, 0, 't'), (0x80, 0x20, 'Z'), (0x80, 0x10, 'X'), (0x2001, 0, 'S')]
        {
            assert_eq!(State::of(state, exit).letter(), letter, "{state:#x} {exit:#x}");
        }
    }

    const DIRECT: u64 = 0xffff_8880_0000_0000;
    const TASK: u64 = 0x2000;
    const EACH: u64 = 0x400;

    fn profile() -> Profile {
        Profile::parse(
            r#"{"banner": "", "image_sha256": "", "source": "made up for tests",
            "symbols": {"init_task": "0xffff888000002000"},
            "types": {
              "task_struct": {"size": 1024, "fields": {"__state": 0, "exit_state": 4, "flags": 8, "pid": 12, "tgid": 16, "tasks": 24, "start_boottime": 0,
                "real_parent": 40, "thread_pid": 48, "real_cred": 56, "signal": 64, "thread_node": 72, "comm": 88}},
              "signal_struct": {"size": 16, "fields": {"thread_head": 0}},
              "cred": {"size": 8, "fields": {"uid": 0}},
              "pid": {"size": 64, "fields": {"level": 0, "numbers": 8}},
              "upid": {"size": 16, "fields": {"nr": 0, "ns": 8}},
              "pid_namespace": {"size": 8, "fields": {"ns": 0}},
              "ns_common": {"size": 8, "fields": {"inum": 0}}}}"#,
        )
        .unwrap()
    }

    fn put(bytes: &mut [u8], at: u64, value: u64) {
        bytes[at as usize..at as usize + 8].copy_from_slice(&value.to_le_bytes());
    }

    /// A machine's memory with `count` processes of one thread each, in a
    /// namespace of their own but for the first.
    fn machine(count: u64) -> Vec<u8> {
        let mut bytes = vec![0; 0x10000];
        put(&mut bytes, ((DIRECT >> 39) & 0x1ff) * 8, 0x1003);
        put(&mut bytes, 0x1000, 0x83);
        for n in 0..count {
            let at = TASK + n * EACH;
            let (before, after) = ((n + count - 1) % count, (n + 1) % count);
            put(&mut bytes, at, 1);
            put(&mut bytes, at + 12, n | n << 32);
            put(&mut bytes, at + 24, DIRECT + TASK + after * EACH + 24);
            put(&mut bytes, at + 32, DIRECT + TASK + before * EACH + 24);
            put(&mut bytes, at + 40, DIRECT + TASK);
            put(&mut bytes, at + 48, DIRECT + at + 0x100);
            put(&mut bytes, at + 56, DIRECT + at + 0x200);
            put(&mut bytes, at + 64, DIRECT + at + 0x300);
            put(&mut bytes, at + 72, DIRECT + at + 0x300);
            put(&mut bytes, at + 80, DIRECT + at + 0x300);
            put(&mut bytes, at + 0x300, DIRECT + at + 72);
            put(&mut bytes, at + 0x308, DIRECT + at + 72);
            bytes[at as usize + 88..at as usize + 92].copy_from_slice(b"some");
            put(&mut bytes, at + 0x100, u64::from(n > 0));
            put(&mut bytes, at + 0x108, n);
            put(&mut bytes, at + 0x118, n + 100);
            put(&mut bytes, at + 0x110, DIRECT + at + 0x380);
            put(&mut bytes, at + 0x120, DIRECT + at + 0x380);
            put(&mut bytes, at + 0x380, 700 + n);
            put(&mut bytes, at + 0x200, 1000 + n);
        }
        bytes
    }

    struct Found {
        processes: Vec<Process>,
        doubts: Vec<String>,
    }

    fn walk(bytes: Vec<u8>) -> Result<Found> {
        let memory = Memory::new(Box::new(Flat::new(Cursor::new(bytes)).unwrap()), 1000);
        let profile = profile();
        let mut doubts = Vec::new();
        let processes = processes(&Kernel::new(&memory, &profile, 0, Levels::Four, 0, 0, DIRECT, 0), &mut doubts)?;
        Ok(Found { processes, doubts })
    }

    fn ids(found: &Found) -> Vec<u32> {
        found.processes.iter().map(|process| process.pid).collect()
    }

    #[test]
    fn every_process_is_found_with_both_its_ids() {
        let found = walk(machine(5)).unwrap();
        assert_eq!(found.doubts, Vec::<String>::new());
        assert_eq!(ids(&found), [1, 2, 3, 4]);
        let third = &found.processes[2];
        assert_eq!((third.inner_pid, third.depth, third.namespace, third.uid, third.name.as_str(), third.threads.len()), (103, 1, 703, 1003, "some", 1));
    }

    /// Held still between the two writes of a removal, or the four of an
    /// addition, the list is broken one way only.
    #[test]
    fn a_list_broken_in_the_middle_is_said_and_walked_from_both_ends() {
        let mut bytes = machine(6);
        put(&mut bytes, TASK + 3 * EACH + 32, DIRECT + TASK + EACH + 24);
        let found = walk(bytes).unwrap();
        assert_eq!(found.doubts.len(), 1, "{:?}", found.doubts);
        assert_eq!(ids(&found), [1, 2, 3, 4, 5]);
    }

    #[test]
    fn a_list_that_comes_back_to_the_middle_ends() {
        let mut bytes = machine(6);
        put(&mut bytes, TASK + 5 * EACH + 24, DIRECT + TASK + 2 * EACH + 24);
        put(&mut bytes, TASK + 2 * EACH + 32, DIRECT + TASK + 5 * EACH + 24);
        let found = walk(bytes).unwrap();
        assert!(!found.doubts.is_empty());
        assert!(ids(&found).contains(&1));
    }

    #[test]
    fn a_list_that_leads_nowhere_is_said() {
        for to in [0, 0xdead_0000_0000_0100, DIRECT + 0xffff_f000, u64::MAX - 3] {
            let mut bytes = machine(6);
            put(&mut bytes, TASK + 2 * EACH + 24, to);
            let found = walk(bytes).unwrap();
            assert_eq!(ids(&found), [1, 2, 3, 4, 5], "{to:#x}");
            assert!(!found.doubts.is_empty());
        }
    }

    /// Whatever a guest puts in its memory, the walk ends and does not panic.
    #[test]
    fn any_bytes_at_all_end_the_walk() {
        let mut random = 0x9e37_79b9_7f4a_7c15u64;
        let mut next = || {
            random ^= random << 13;
            random ^= random >> 7;
            random ^= random << 17;
            random
        };
        for _ in 0..3000 {
            let mut bytes = machine(8);
            for _ in 0..1 + next() % 6 {
                let at = TASK + next() % (8 * EACH / 8) * 8;
                let value = match next() % 4 {
                    0 => next(),
                    1 => DIRECT + next() % 0x10000,
                    2 => DIRECT + TASK + next() % 8 * EACH + 24,
                    _ => next() % 64,
                };
                put(&mut bytes, at, value);
            }
            let _ = walk(bytes);
        }
    }
}
