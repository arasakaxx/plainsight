//! What virtax machines run, read out of their memory from outside them.

mod broker;
mod hold;
mod manifest;
mod read;
mod view;

use std::fs::File;
use std::io::{BufWriter, Write};
use std::os::unix::fs::FileExt;
use std::process::ExitCode;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use plainsight_core::mem::{Memory, PAGE, write_pages};
use plainsight_core::snapshot::{Difference, Snapshot};
use plainsight_core::{Error, Result};
use serde::Serialize;

use crate::manifest::Manifest;
use crate::read::{Family, How, let_go, open, read};

const USAGE: &str = "\
What a virtax machine runs, read out of its memory from outside it.

  plainsight ps MACHINE            its processes (--threads: their threads too)
  plainsight ss MACHINE            its listening TCP and bound UDP sockets
  plainsight lsmod MACHINE         its kernel's modules
  plainsight capture MACHINE       captures a point, and keeps a manifest of what is inside it
  plainsight show POINT            what is inside a point, from its manifest; starts nothing
  plainsight family POINT|MACHINE  every machine from one point, and how each differs from it
  plainsight dump MACHINE FILE     its memory, into a file

MACHINE is an id or a name, or file:PATH for a dump.

  --json           print the answer as JSON
  --wide           whole command lines (ps, show); the first 4096 bytes are read of each
  --no-kernel      leave out the kernel's own threads, and say how many (ps, show)
  --live           read the machine while it runs, without pausing it
  --keep FILE      keep the pages that were read (ps, ss, lsmod)
  --name NAME      what to call the point (capture)
  --no-label       do not write the manifest's hash on the point (capture)
  --without-hooks  capture a machine that has guest services: their before-capture hook is NOT called

It ends with 0, with 3 when something it read did not hold together (each such
thing is a DOUBT in the answer), and with 1 when it could not answer.
";

#[derive(Default)]
struct Options {
    live: bool,
    json: bool,
    threads: bool,
    wide: bool,
    no_kernel: bool,
    no_label: bool,
    without_hooks: bool,
    keep: Option<String>,
    name: Option<String>,
    rest: Vec<String>,
}

fn main() -> ExitCode {
    match run() {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(3),
        Err(error) => {
            eprintln!("plainsight: {}", error.to_string().chars().map(|c| if c.is_control() && c != '\n' { '\u{fffd}' } else { c }).collect::<String>());
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<bool> {
    let mut options = Options::default();
    let mut arguments = std::env::args().skip(1);
    while let Some(argument) = arguments.next() {
        let mut value = || arguments.next().map(Some).ok_or_else(|| Error::Source(format!("{argument} needs a value")));
        match argument.as_str() {
            "--live" => options.live = true,
            "--json" => options.json = true,
            "--wide" => options.wide = true,
            "--threads" => options.threads = true,
            "--no-kernel" => options.no_kernel = true,
            "--no-label" => options.no_label = true,
            "--without-hooks" => options.without_hooks = true,
            "--keep" => options.keep = value()?,
            "--name" => options.name = value()?,
            "--help" | "-h" => {
                print!("{USAGE}");
                return Ok(true);
            }
            "--version" => {
                println!("plainsight {}", env!("CARGO_PKG_VERSION"));
                return Ok(true);
            }
            other if other.starts_with("--") => return Err(Error::Source(format!("no such option: {other}\n\n{USAGE}"))),
            _ => options.rest.push(argument),
        }
    }
    if options.no_kernel && options.json {
        return Err(Error::Source("--no-kernel is for the lists that are printed; in JSON each process says whether it is a kernel_thread".into()));
    }
    let words: Vec<&str> = options.rest.iter().map(String::as_str).collect();
    match words.as_slice() {
        [what @ ("ps" | "ss" | "lsmod"), machine] => list(what, machine, &options),
        ["dump", machine, file] => dump(machine, file, &options),
        ["capture", machine] => capture(machine, &options),
        ["show", point] => show(point, &options),
        ["family", of] => family(of, &options),
        ["watchdog", machine, most] => {
            let most = Duration::from_millis(most.parse().map_err(|_| Error::Source("not a time".into()))?);
            if hold::watch(machine, most)? {
                std::process::exit(hold::TIME_UP.into());
            }
            Ok(true)
        }
        _ => Err(Error::Source(USAGE.into())),
    }
}

/// From here on a reader that goes away, such as `head`, just ends this. Not
/// before: a machine may be held still until then.
fn printing() {
    // SAFETY: it sets the signal back to what it is for any program.
    unsafe { libc::signal(libc::SIGPIPE, libc::SIG_DFL) };
}

fn json(answer: &impl Serialize) -> Result<()> {
    println!("{}", serde_json::to_string_pretty(answer).map_err(|error| Error::Source(error.to_string()))?);
    Ok(())
}

fn list(what: &str, machine: &str, options: &Options) -> Result<bool> {
    #[derive(Serialize)]
    struct Answer<'a> {
        how: &'a How,
        #[serde(flatten)]
        snapshot: &'a Snapshot,
    }
    let (snapshot, how) = read(open(machine, options.live)?, None, options.keep.as_deref())?;
    let (shown, left_out) = view::shown(&snapshot.processes, options.no_kernel && what == "ps");
    printing();
    if options.json {
        json(&Answer { how: &how, snapshot: &snapshot })?;
    } else {
        match what {
            "ps" => view::processes(&shown, options.threads, options.wide),
            "ss" => view::sockets(&snapshot),
            _ => view::modules(&snapshot.modules),
        }
        view::doubts(&snapshot.doubts);
    }
    eprintln!("{}; {}", view::count(shown.len(), left_out), view::how(&how));
    Ok(snapshot.doubts.is_empty())
}

fn capture(machine: &str, options: &Options) -> Result<bool> {
    let machine = hold::find(machine)?;
    if machine.services > 0 && !options.without_hooks {
        return Err(Error::Source(format!(
            "{} has guest services, and virtax calls their before-capture hook only on a machine that runs, while this pauses it first. \
             Give --without-hooks to capture it all the same, without the hook",
            machine.name
        )));
    }
    let before = broker::layers()?.remove(&machine.id);
    let opened = read::open_machine(&machine, false)?;
    let (held, since, state, own) = (opened.held, opened.since, opened.state, opened.own);
    // It stays held still until the point is captured, so that the manifest
    // and the point are of one moment.
    let taken = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_secs());
    let (snapshot, mut how) = read(read::Opened { source: Box::new(opened.source), own, held: None, since, state }, None, None)?;
    let mut arguments = vec!["machine", "capture", &machine.id];
    if let Some(name) = &options.name {
        arguments.extend(["--name", name]);
    }
    let point = hold::vx(&arguments);
    let wrong = let_go(held, since, &mut how);
    let point = point?;
    if let Some(wrong) = wrong {
        return Err(Error::Source(format!("no manifest was written for the point {}: {wrong}", point["id"])));
    }
    let point = point["id"].as_str().ok_or_else(|| Error::Source("vx machine capture named no point".into()))?.to_owned();
    // The layer that was the machine's own is the point's now, on top of
    // those under it; anything else means more happened than this capture.
    // The worker writes its record a moment after the capture has answered.
    let mut layers = None;
    for _ in 0..20 {
        let after = broker::layers()?.remove(&machine.id);
        if let (Some(before), Some(after)) = (&before, after)
            && after.under.split_last() == Some((&before.own, &before.under))
        {
            layers = Some(after.under);
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let manifest = Manifest { plainsight: 1, point, machine: machine.id, machine_name: machine.name, taken, layers, how, snapshot };
    let path = manifest.keep(!options.no_label)?;
    printing();
    if options.json {
        json(&manifest)?;
    } else {
        println!("{}", manifest.point);
    }
    eprintln!(
        "{} processes, {} sockets and {} modules are in {}; {}",
        manifest.snapshot.processes.len(),
        manifest.snapshot.sockets.len(),
        manifest.snapshot.modules.len(),
        path.display(),
        view::how(&manifest.how)
    );
    if options.without_hooks {
        eprintln!("the before-capture hook of its guest services was not called");
    }
    Ok(manifest.snapshot.doubts.is_empty())
}

fn show(point: &str, options: &Options) -> Result<bool> {
    let manifest = Manifest::of(point)?;
    printing();
    if options.json {
        json(&manifest)?;
    } else {
        println!("{point}, captured of {} ({}) on {}\n", view::plain(&manifest.machine_name), manifest.machine, view::moment(manifest.taken));
        let (shown, left_out) = view::shown(&manifest.snapshot.processes, options.no_kernel);
        view::processes(&shown, options.threads, options.wide);
        println!("{}", view::count(shown.len(), left_out));
        println!();
        view::sockets(&manifest.snapshot);
        println!();
        view::modules(&manifest.snapshot.modules);
        view::doubts(&manifest.snapshot.doubts);
    }
    Ok(manifest.snapshot.doubts.is_empty())
}

#[derive(Serialize)]
struct MemberAnswer {
    machine: String,
    name: String,
    how: Option<How>,
    /// Against the point's manifest, when there is one.
    difference: Option<Difference>,
    snapshot: Option<Snapshot>,
    failed: Option<String>,
}

fn family(of: &str, options: &Options) -> Result<bool> {
    if options.live {
        return Err(Error::Source("a family is read of machines held still: which pages are a machine's own changes while it runs".into()));
    }
    let point = if of.starts_with("pnt_") { Some(Manifest::of(of)?) } else { None };
    let machines = hold::machines()?;
    let recorded = broker::layers()?;
    let under = match &point {
        Some(point) => point.layers.clone().ok_or_else(|| Error::Source("the manifest does not say which layers the point is".into()))?,
        None => recorded
            .get(&hold::find(of)?.id)
            .map(|layers| layers.under.clone())
            .ok_or_else(|| Error::Source(format!("the worker's record does not say what the memory of {of} lies over")))?,
    };
    if under.is_empty() {
        return Err(Error::Source(format!("{of} was not started from a point, and none was captured of it: it has no family")));
    }
    let mut family = Family::default();
    let mut answers = Vec::new();
    let mut elsewhere = Vec::new();
    for machine in machines {
        let Some(layers) = recorded.get(&machine.id) else {
            if matches!(machine.phase.as_str(), "running" | "paused") {
                eprintln!("{} is left out: the worker's record does not say what its memory lies over", machine.id);
            }
            continue;
        };
        if layers.under != under || !layers.sure {
            // From the same point, but captured, hibernated or moved since:
            // what it changed before that is not in its own layer now, so
            // what it reads of the family would not be the family's.
            if layers.under.starts_with(&under) {
                elsewhere.push(machine);
            }
            continue;
        }
        let read = family.read(&machine, layers);
        answers.push(answer(machine, read, point.as_ref()));
    }
    for machine in elsewhere {
        let read = open(&machine.id, false).and_then(|opened| read(opened, None, None));
        answers.push(answer(machine, read, point.as_ref()));
    }
    let well = answers.iter().all(|answer| answer.failed.is_none() && answer.snapshot.as_ref().is_some_and(|snapshot| snapshot.doubts.is_empty()));
    printing();
    if options.json {
        json(&answers)?;
        return Ok(well);
    }
    for answer in &answers {
        println!("{} {}", answer.machine, view::plain(&answer.name));
        if let Some(why) = &answer.failed {
            println!("    could not be read: {}", view::plain(why));
        }
        let (Some(how), Some(snapshot)) = (&answer.how, &answer.snapshot) else { continue };
        if let (Some(difference), Some(point)) = (&answer.difference, &point) {
            view::difference(difference, &point.snapshot, snapshot);
        }
        view::doubts(&snapshot.doubts);
        let held = how.held_ms.unwrap_or_default();
        match &how.family {
            Some(pages) => println!(
                "      {} pages read of the {} in its own layer, {} read for the family, {} known already; kernel {}; held still for {held:.0} ms",
                pages.read_of_own_layer,
                pages.own_layer,
                pages.read_for_the_family,
                pages.known_already,
                if how.looked_for { "looked for" } else { "where the family has it" }
            ),
            None => println!("      read whole, {} pages, as it was captured, hibernated or moved since; held still for {held:.0} ms", how.pages_read),
        }
    }
    let looked = answers.iter().filter(|answer| answer.how.as_ref().is_some_and(|how| how.looked_for)).count();
    eprintln!("{} machines; the kernel was looked for {looked} times", answers.len());
    Ok(well)
}

fn answer(machine: hold::Machine, read: Result<(Snapshot, How)>, point: Option<&Manifest>) -> MemberAnswer {
    let (machine, name) = (machine.id, machine.name);
    match read {
        Ok((snapshot, how)) => {
            let difference = point.map(|point| Difference::between(&point.snapshot, &snapshot));
            MemberAnswer { machine, name, how: Some(how), difference, snapshot: Some(snapshot), failed: None }
        }
        Err(error) => MemberAnswer { machine, name, how: None, difference: None, snapshot: None, failed: Some(error.to_string()) },
    }
}

pub fn keep(path: &str, memory: &Memory) -> Result<()> {
    let failed = |error: std::io::Error| Error::Source(format!("{path}: {error}"));
    let pages = memory.read_so_far();
    write_pages(BufWriter::new(File::create(path).map_err(failed)?), memory.size(), false, pages.iter().map(|(offset, page)| (*offset, &**page))).map_err(failed)
}

fn dump(machine: &str, path: &str, options: &Options) -> Result<bool> {
    const GROUP: u64 = 256 * PAGE;
    let mut opened = open(machine, options.live)?;
    let failed = |error: std::io::Error| Error::Source(format!("{path}: {error}"));
    let file = File::create(path).map_err(failed)?;
    let size = opened.source.size();
    file.set_len(size).map_err(failed)?;
    let mut group = vec![0; GROUP as usize];
    let mut kept = 0u64;
    let result = (|| {
        for from in (0..size).step_by(GROUP as usize) {
            let group = &mut group[..(size - from).min(GROUP) as usize];
            opened.source.pages(from, group)?;
            for (n, page) in group.chunks(PAGE as usize).enumerate() {
                if page.iter().any(|byte| *byte != 0) {
                    file.write_all_at(page, from + n as u64 * PAGE).map_err(failed)?;
                    kept += 1;
                }
            }
        }
        (&file).flush().map_err(failed)
    })();
    let mut how = How::default();
    if let Some(wrong) = let_go(opened.held, opened.since, &mut how) {
        return Err(Error::Source(wrong));
    }
    result?;
    eprintln!("{kept} pages of {} hold something; {}, {:.1} s in all", size / PAGE, opened.state, opened.since.elapsed().as_secs_f64());
    Ok(true)
}
