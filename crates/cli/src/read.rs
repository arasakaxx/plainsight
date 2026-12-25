//! Reads one machine, or a file of one, whole.

use std::fs::File;
use std::rc::Rc;
use std::time::{Duration, Instant};

use plainsight_core::family::{Counts, Member, Shared};
use plainsight_core::kallsyms::describe;
use plainsight_core::kernel::Kernel;
use plainsight_core::locate::{at, locate};
use plainsight_core::mem::{Flat, Memory, PagesFile, PhysMem};
use plainsight_core::profile::Profile;
use plainsight_core::snapshot::{Snapshot, Walks};
use plainsight_core::{Error, Result};
use serde::{Deserialize, Serialize};

use crate::broker::{Broker, Layers, Live};
use crate::hold::{Held, Machine, find};

const PROFILES: &[&str] = &[include_str!("../../../profiles/virtax-6.18.66-x86_64.json")];

/// The longest a machine is held still.
const MOST_HELD: Duration = Duration::from_secs(20);
/// The most pages a walk may read: 1 GiB.
const MOST_PAGES: u64 = 1 << 18;

/// How a machine was read.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct How {
    pub state: String,
    pub pages_read: u64,
    pub read_ms: f64,
    /// From asking for the pause until the machine ran again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub held_ms: Option<f64>,
    pub kernel: String,
    pub kernel_at: u64,
    pub slid_by: u64,
    pub levels: u32,
    /// Whether the kernel was looked for, or was where the family has it.
    pub looked_for: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub family: Option<FamilyPages>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub own_tables: Option<OwnTables>,
    /// Of a machine that ran while it was read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub walks: Option<Walks>,
}

/// For a kernel described by what it carries itself.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct OwnTables {
    pub symbols: usize,
    /// How long it took to find and read them, before any pause.
    pub found_ms: f64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct FamilyPages {
    /// The size of the machine's own layer.
    pub own_layer: u64,
    pub read_of_own_layer: u64,
    pub read_for_the_family: u64,
    pub known_already: u64,
}

const RUNNING: &str = "running while read";
/// How long a running machine is read again until it says the same twice.
const MOST_SETTLING: Duration = Duration::from_secs(2);

/// A kernel described from its own tables in memory, and where it is.
pub struct Own {
    profile: Profile,
    text: u64,
    symbols: usize,
    ms: f64,
}

fn own_kernel(source: &mut dyn PhysMem) -> Result<Own> {
    let began = Instant::now();
    let found = describe(source)?;
    Ok(Own { profile: found.profile, text: found.text, symbols: found.symbols, ms: began.elapsed().as_secs_f64() * 1e3 })
}

pub struct Opened {
    pub source: Box<dyn PhysMem>,
    /// What was found of a kernel that no profile is shipped for.
    pub own: Option<Own>,
    pub held: Option<Held>,
    pub since: Instant,
    pub state: &'static str,
}

fn most_held() -> Duration {
    // Shorter for the test of what happens when the time is up.
    let asked = std::env::var("PLAINSIGHT_MOST_HELD_MS").ok().and_then(|text| text.parse().ok()).map(Duration::from_millis);
    asked.map_or(MOST_HELD, |asked| asked.min(MOST_HELD))
}

pub fn open(machine: &str, live: bool) -> Result<Opened> {
    let Some(path) = machine.strip_prefix("file:") else {
        return Ok(open_machine(&find(machine)?, live)?.boxed());
    };
    let open = || File::open(path).map_err(|error| Error::Source(format!("{path}: {error}")));
    let mut source: Box<dyn PhysMem> = match PagesFile::open(open()?) {
        Ok(pages) => Box::new(pages),
        Err(_) => Box::new(Flat::new(open()?).map_err(|error| Error::Source(format!("{path}: {error}")))?),
    };
    // The kernels there are profiles for are looked for first; of any other
    // the file itself may tell, if it is whole.
    let known = {
        let memory = Memory::new(source, MOST_PAGES);
        let known = profiles()?.iter().any(|profile| locate(&memory, profile).is_ok());
        source = memory.into_source();
        known
    };
    let own = if known { None } else { Some(own_kernel(&mut source)?) };
    Ok(Opened { source, own, held: None, since: Instant::now(), state: "a file" })
}

pub struct OpenedLive {
    pub source: Live,
    pub own: Option<Own>,
    pub held: Option<Held>,
    pub since: Instant,
    pub state: &'static str,
}

impl OpenedLive {
    fn boxed(self) -> Opened {
        Opened { source: Box::new(self.source), own: self.own, held: self.held, since: self.since, state: self.state }
    }
}

pub fn open_machine(machine: &Machine, live: bool) -> Result<OpenedLive> {
    // The broker first: a machine that cannot be read is not paused for it.
    let mut source = Live::new(Broker::start(&machine.id)?)?;
    // An efi machine has a kernel of its own. Its tables of symbols and types
    // never change, so they are read while it still runs, which takes long,
    // and what is made of them is checked again once it is held still.
    let own = if machine.kind == "efi" { Some(own_kernel(&mut source)?) } else { None };
    let since = Instant::now();
    let held = if live { None } else { Held::pause(machine, most_held())? };
    let state = match (&held, live) {
        (Some(_), _) => "paused for this",
        (None, false) => "found paused",
        (None, true) => RUNNING,
    };
    Ok(OpenedLive { source, own, held, since, state })
}

fn profiles() -> Result<Vec<Profile>> {
    PROFILES.iter().map(|text| Profile::parse(text)).collect()
}

/// Finds the kernel, at `known` if it is there, and reads what it runs.
fn walk(memory: &Memory, own: Option<&Own>, known: Option<u64>, running: Option<Duration>, how: &mut How) -> Result<Snapshot> {
    let mut take = |kernel: Kernel, looked_for: bool| {
        how.kernel = kernel.profile.banner.split(" (").next().unwrap_or_default().to_owned();
        (how.kernel_at, how.slid_by, how.levels, how.looked_for) = (kernel.text, kernel.slide, kernel.levels.count(), looked_for);
        if let Some(most) = running {
            let (snapshot, walks) = Snapshot::settle(&kernel, most)?;
            how.walks = Some(walks);
            return Ok(snapshot);
        }
        Snapshot::take(&kernel)
    };
    if let Some(own) = own {
        return take(at(memory, &own.profile, own.text)?, true);
    }
    let profiles = profiles()?;
    if let Some(text) = known {
        for profile in &profiles {
            if let Ok(kernel) = at(memory, profile, text) {
                return take(kernel, false);
            }
        }
    }
    let mut answer = Err(Error::NoKernel("no profiles".into()));
    for profile in &profiles {
        match locate(memory, profile) {
            Ok(kernel) => return take(kernel, true),
            Err(error @ Error::NoKernel(_)) => answer = Err(error),
            Err(error) => return Err(error),
        }
    }
    answer
}

pub fn read(opened: Opened, known: Option<u64>, keep: Option<&str>) -> Result<(Snapshot, How)> {
    let mut how = How { state: opened.state.into(), ..How::default() };
    let running = (opened.state == RUNNING).then_some(MOST_SETTLING);
    how.own_tables = opened.own.as_ref().map(|own| OwnTables { symbols: own.symbols, found_ms: own.ms });
    let memory = Memory::new(opened.source, MOST_PAGES);
    let began = Instant::now();
    let answer = walk(&memory, opened.own.as_ref(), known, running, &mut how);
    how.read_ms = began.elapsed().as_secs_f64() * 1e3;
    how.pages_read = memory.pages_read();
    let let_go = let_go(opened.held, opened.since, &mut how);
    if let Some(path) = keep {
        crate::keep(path, &memory)?;
    }
    let mut answer = answer?;
    answer.doubts.extend(let_go);
    Ok((answer, how))
}

/// Resumes the machine, and gives what is to be said if that went wrong.
pub fn let_go(held: Option<Held>, since: Instant, how: &mut How) -> Option<String> {
    let held = held?;
    let wrong = held.resume().err().map(|error| error.to_string());
    how.held_ms = Some(since.elapsed().as_secs_f64() * 1e3);
    wrong
}

/// A family's shared pages, and where its kernel is.
#[derive(Default)]
pub struct Family {
    shared: Rc<Shared>,
    kernel_at: Option<u64>,
}

impl Family {
    /// Reads one member. `layers` is the record's word on it from before it
    /// was held still. When that is not so any more it is read whole, since
    /// which pages are the family's cannot be told.
    pub fn read(&mut self, machine: &Machine, layers: &Layers) -> Result<(Snapshot, How)> {
        let OpenedLive { mut source, own: tables, held, since, state } = open_machine(machine, false)?;
        let Some(own) = source.own(layers)? else {
            return read(Opened { source: Box::new(source), own: tables, held, since, state }, None, None);
        };
        let own_layer = own.iter().map(|(_, size)| size / 4096).sum();
        let (member, counts): (_, Rc<Counts>) = Member::new(Box::new(source), own, self.shared.clone());
        let (snapshot, mut how) = read(Opened { source: Box::new(member), own: tables, held, since, state }, self.kernel_at, None)?;
        self.kernel_at = Some(how.kernel_at);
        how.family = Some(FamilyPages {
            own_layer,
            read_of_own_layer: counts.own.get(),
            read_for_the_family: counts.first.get(),
            known_already: counts.known.get(),
        });
        Ok((snapshot, how))
    }
}
