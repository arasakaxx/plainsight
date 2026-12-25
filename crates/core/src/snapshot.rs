//! Everything read of a machine at once, and how two of them differ.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use std::time::{Duration, Instant};

use crate::{Error, Result};
use crate::kernel::Kernel;
use crate::modules::{Module, modules};
use crate::net::{Socket, sockets};
use crate::tasks::{Process, State, by_id, processes};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Snapshot {
    pub processes: Vec<Process>,
    pub sockets: Vec<Socket>,
    pub modules: Vec<Module>,
    /// What did not hold together. A snapshot with any may lack something.
    pub doubts: Vec<String>,
}

impl Snapshot {
    pub fn take(kernel: &Kernel) -> Result<Self> {
        let mut doubts = Vec::new();
        let processes = processes(kernel, &mut doubts)?;
        match by_id(kernel) {
            Ok(ids) => {
                let listed: BTreeSet<u32> = processes.iter().map(|process| process.pid).collect();
                let some = |ids: Vec<&u32>| ids.iter().take(8).map(|id| id.to_string()).collect::<Vec<_>>().join(" ");
                if ids != listed {
                    let (listed_only, ids_only) = (listed.difference(&ids).collect(), ids.difference(&listed).collect());
                    doubts.push(format!("the list of processes and the table of ids differ: only in the list [{}], only in the table [{}]", some(listed_only), some(ids_only)));
                }
            }
            Err(error @ (Error::Budget { .. } | Error::Source(_) | Error::Profile(_))) => return Err(error),
            Err(error) => doubts.push(format!("the table of ids cannot be read: {error}")),
        }
        let sockets = sockets(kernel, &processes, &mut doubts)?;
        let modules = modules(kernel, &mut doubts)?;
        Ok(Self { processes, sockets, modules, doubts })
    }
}

/// What a machine has that another had not, and the other way round. The
/// kernel's own threads come and go by themselves and are only counted.
/// How a running machine was read.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Walks {
    pub walks: u32,
    /// How many of them contradicted themselves.
    pub in_doubt: u32,
    /// Whether the last two said the same.
    pub agreed: bool,
}

impl Snapshot {
    /// Reads a machine that runs meanwhile: over and over, all anew, until
    /// two readings in a row hold and say the same, or `most` is over. Then
    /// the last that held is given, and that the machine kept changing is
    /// one of its doubts.
    ///
    /// # Errors
    ///
    /// When no reading could be made at all.
    pub fn settle(kernel: &Kernel, most: Duration) -> Result<(Self, Walks)> {
        let began = Instant::now();
        let mut said = Walks::default();
        let mut held: Option<Self> = None;
        let mut before: Option<Self> = None;
        let mut last = None;
        while said.walks < 2 || began.elapsed() < most {
            kernel.refresh()?;
            said.walks += 1;
            let now = match Self::take(kernel) {
                Ok(now) => now,
                Err(error @ (Error::Budget { .. } | Error::Source(_) | Error::Profile(_))) => return Err(error),
                Err(error) => {
                    said.in_doubt += 1;
                    before = None;
                    last = Some(Err(error));
                    continue;
                }
            };
            if !now.doubts.is_empty() {
                said.in_doubt += 1;
                before = None;
                last = Some(Ok(now));
                continue;
            }
            if before.as_ref().is_some_and(|before| before.settled() == now.settled()) {
                said.agreed = true;
                return Ok((now, said));
            }
            before = Some(now.clone());
            held = Some(now);
        }
        let walks = said.walks;
        let mut answer = match (held, last) {
            (Some(held), _) => held,
            (None, Some(last)) => last?,
            (None, None) => return Err(Error::Invalid("the machine was not read".into())),
        };
        answer.doubts.push(format!("the machine kept changing: no two of {walks} readings in a row said the same, and {} contradicted themselves", said.in_doubt));
        Ok((answer, said))
    }

    /// What has to be the same for two readings to agree: all but what a
    /// machine at rest changes too, whether a task runs or sleeps and how
    /// often a module is used.
    fn settled(&self) -> Self {
        let mut all = self.clone();
        for process in &mut all.processes {
            process.state = State::Other;
            process.threads.iter_mut().for_each(|thread| thread.state = State::Other);
        }
        all.modules.iter_mut().for_each(|module| module.used = 0);
        all
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Difference {
    pub started: Vec<Process>,
    pub ended: Vec<Process>,
    /// Processes that run something else now: the name before, and now.
    pub renamed: Vec<(String, Process)>,
    pub opened: Vec<Socket>,
    pub closed: Vec<Socket>,
    pub loaded: Vec<Module>,
    pub unloaded: Vec<Module>,
    pub kernel_threads_started: usize,
    pub kernel_threads_ended: usize,
}

impl Difference {
    pub fn between(before: &Snapshot, now: &Snapshot) -> Self {
        // An id can be given out again: a process is the same one only when
        // it also began at the same moment. One that has ended, and only
        // waits for its parent to ask, counts as ended.
        let index = |of: &Snapshot| -> BTreeMap<(u32, u64), Process> {
            of.processes.iter().filter(|p| !matches!(p.state, State::Zombie | State::Dead)).map(|p| ((p.pid, p.started), p.clone())).collect()
        };
        let (was, is) = (index(before), index(now));
        let mut all = Self::default();
        for (key, process) in &is {
            match was.get(key) {
                None if process.kernel_thread => all.kernel_threads_started += 1,
                None => all.started.push(process.clone()),
                Some(old) if old.name != process.name && !process.kernel_thread => all.renamed.push((old.name.clone(), process.clone())),
                Some(_) => {}
            }
        }
        for (key, process) in &was {
            if !is.contains_key(key) {
                if process.kernel_thread { all.kernel_threads_ended += 1 } else { all.ended.push(process.clone()) }
            }
        }
        (all.opened, all.closed) = apart(&before.sockets, &now.sockets);
        // Its count of users changes all the time.
        let plain = |of: &Snapshot| -> Vec<Module> { of.modules.iter().map(|module| Module { used: 0, ..module.clone() }).collect() };
        (all.loaded, all.unloaded) = apart(&plain(before), &plain(now));
        all
    }

    pub fn is_empty(&self) -> bool {
        self.started.is_empty()
            && self.ended.is_empty()
            && self.renamed.is_empty()
            && self.opened.is_empty()
            && self.closed.is_empty()
            && self.loaded.is_empty()
            && self.unloaded.is_empty()
    }
}

/// What only `now` has, and what only `before` had.
fn apart<T: Ord + Clone>(before: &[T], now: &[T]) -> (Vec<T>, Vec<T>) {
    let (was, is): (BTreeSet<_>, BTreeSet<_>) = (before.iter().collect(), now.iter().collect());
    (is.difference(&was).map(|one| (*one).clone()).collect(), was.difference(&is).map(|one| (*one).clone()).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn process(pid: u32, started: u64, name: &str) -> Process {
        Process { pid, inner_pid: pid, depth: 0, namespace: 0, parent: 1, uid: 0, state: State::Sleeping, kernel_thread: name.starts_with('k'), started, name: name.into(), command: Default::default(), threads: Vec::new(), task: 0 }
    }

    #[test]
    fn an_id_given_out_again_is_another_process() {
        let of = |processes: Vec<Process>| Snapshot { processes, ..Snapshot::default() };
        let before = of(vec![process(1, 0, "init"), process(5, 10, "old"), process(6, 11, "sh"), process(7, 12, "kworker")]);
        let now = of(vec![process(1, 0, "init"), process(5, 99, "old"), process(6, 11, "nginx"), process(8, 98, "kworker")]);
        let found = Difference::between(&before, &now);
        assert_eq!((found.started.len(), found.ended.len(), found.renamed.len()), (1, 1, 1));
        assert_eq!((found.started[0].started, found.ended[0].started, found.renamed[0].0.as_str()), (99, 10, "sh"));
        assert_eq!((found.kernel_threads_started, found.kernel_threads_ended), (1, 1));
        assert!(Difference::between(&before, &before).is_empty());
        let mut now = before.clone();
        now.processes[1].state = State::Zombie;
        assert_eq!(Difference::between(&before, &now).ended.len(), 1);
    }
}
