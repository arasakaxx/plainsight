mod broker;
mod hold;

use std::fs::File;
use std::io::{BufWriter, Write};
use std::process::ExitCode;
use std::time::{Duration, Instant};

use plainsight_core::locate::locate;
use plainsight_core::mem::{Flat, Memory, PAGE, PagesFile, PhysMem, write_pages};
use plainsight_core::profile::Profile;
use plainsight_core::tasks::{Processes, processes};
use plainsight_core::{Error, Result};

const PROFILES: &[&str] = &[include_str!("../../../profiles/virtax-6.18.66-x86_64.json")];

const USAGE: &str = "\
Reads what a virtax machine is running out of its memory, from outside it.

usage: plainsight ps MACHINE [--live] [--json]     its processes
       plainsight dump MACHINE FILE [--live]       its memory, into a file
  MACHINE  a machine's id or name, or file:PATH, a dump or a capture
  --live   do not pause the machine while it is read
  --keep FILE  also keep the pages that were read
";

/// The longest a machine is held still.
const MOST_HELD: Duration = Duration::from_secs(20);

fn most_held() -> Duration {
    // Shorter for the test of what happens when the time is up.
    let asked = std::env::var("PLAINSIGHT_MOST_HELD_MS").ok().and_then(|text| text.parse().ok()).map(Duration::from_millis);
    asked.map_or(MOST_HELD, |asked| asked.min(MOST_HELD))
}
/// The most pages a walk may read: 1 GiB.
const MOST_PAGES: u64 = 1 << 18;

struct Options {
    live: bool,
    json: bool,
    threads: bool,
    keep: Option<String>,
    rest: Vec<String>,
}

fn main() -> ExitCode {
    match run() {
        Ok(true) => ExitCode::SUCCESS,
        // An answer was given, but something in it did not hold together.
        Ok(false) => ExitCode::from(3),
        Err(error) => {
            eprintln!("plainsight: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<bool> {
    let mut options = Options { live: false, json: false, threads: false, keep: None, rest: Vec::new() };
    let mut arguments = std::env::args().skip(1);
    while let Some(argument) = arguments.next() {
        match argument.as_str() {
            "--live" => options.live = true,
            "--json" => options.json = true,
            "--threads" => options.threads = true,
            "--keep" => options.keep = arguments.next(),
            "--help" | "-h" => {
                print!("{USAGE}");
                return Ok(true);
            }
            other if other.starts_with("--") => return Err(Error::Source(format!("no such option: {other}\n\n{USAGE}"))),
            _ => options.rest.push(argument),
        }
    }
    let words: Vec<&str> = options.rest.iter().map(String::as_str).collect();
    match words.as_slice() {
        ["ps", machine] => ps(machine, &options),
        ["dump", machine, file] => dump(machine, file, &options),
        ["watchdog", machine, most] => {
            hold::watch(machine, Duration::from_millis(most.parse().map_err(|_| Error::Source("not a time".into()))?)).map(|time_up| {
                if time_up { std::process::exit(hold::TIME_UP.into()) } else { true }
            })
        }
        _ => Err(Error::Source(USAGE.into())),
    }
}

struct Opened {
    source: Box<dyn PhysMem>,
    held: Option<hold::Held>,
    since: Instant,
    paused: &'static str,
}

fn open(machine: &str, options: &Options) -> Result<Opened> {
    if let Some(path) = machine.strip_prefix("file:") {
        let open = || File::open(path).map_err(|error| Error::Source(format!("{path}: {error}")));
        let source: Box<dyn PhysMem> = match PagesFile::open(open()?) {
            Ok(pages) => Box::new(pages),
            Err(_) => Box::new(Flat::new(open()?).map_err(|error| Error::Source(format!("{path}: {error}")))?),
        };
        return Ok(Opened { source, held: None, since: Instant::now(), paused: "a file" });
    }
    let machine = hold::find(machine)?;
    // The broker first: a machine that cannot be read is not paused for it.
    let live = broker::Live::new(broker::Broker::start(&machine.id)?)?;
    let since = Instant::now();
    let held = if options.live { None } else { hold::Held::pause(&machine, most_held())? };
    let paused = match (&held, options.live) {
        (Some(_), _) => "paused for this",
        (None, false) => "found paused",
        (None, true) => "running while read",
    };
    Ok(Opened { source: Box::new(live), held, since, paused })
}

fn ps(machine: &str, options: &Options) -> Result<bool> {
    let opened = open(machine, options)?;
    let read = Instant::now();
    let memory = Memory::new(opened.source, MOST_PAGES);
    let profiles = PROFILES.iter().map(|text| Profile::parse(text)).collect::<Result<Vec<_>>>()?;
    let mut answer = Err(Error::NoKernel("no profiles".into()));
    let mut found = String::new();
    for profile in &profiles {
        answer = locate(&memory, profile).and_then(|kernel| {
            found = format!("{} levels, slid by {:#x}, loaded at {:#x}", kernel.levels.count(), kernel.slide, kernel.text);
            processes(&kernel)
        });
        if !matches!(answer, Err(Error::NoKernel(_))) {
            break;
        }
    }
    let took = read.elapsed();
    let let_go = opened.held.and_then(|held| held.resume().err()).map(|error| error.to_string());
    let held_for = opened.since.elapsed();
    if let Some(path) = &options.keep {
        keep(path, memory.size(), false, &memory)?;
    }
    let mut answer = answer?;
    if let Some(why) = let_go {
        answer.doubts.push(why);
    }
    if options.json {
        println!("{}", serde_json::to_string_pretty(&answer).map_err(|error| Error::Source(error.to_string()))?);
    } else {
        show(&answer, options.threads);
    }
    eprintln!(
        "{} processes; {} pages read in {:.1} ms; {}, {:.0} ms in all; {found}",
        answer.processes.len(),
        memory.pages_read(),
        took.as_secs_f64() * 1e3,
        opened.paused,
        held_for.as_secs_f64() * 1e3,
    );
    Ok(answer.doubts.is_empty())
}

/// A name as the guest wrote it, with nothing that would move the cursor.
fn plain(name: &str) -> String {
    name.chars().map(|c| if c.is_control() { '\u{fffd}' } else { c }).collect()
}

fn show(answer: &Processes, threads: bool) {
    println!("{:>7} {:>7} {:>7} {:>6} S {:>4} NAME", "PID", "INSIDE", "PARENT", "UID", "THR");
    for process in &answer.processes {
        let inside = if process.depth == 0 { "-".into() } else { process.inner_pid.to_string() };
        let name = plain(&process.name);
        let name = if process.kernel_thread { format!("[{name}]") } else { name };
        println!(
            "{:>7} {inside:>7} {:>7} {:>6} {} {:>4} {name}",
            process.pid,
            process.parent,
            process.uid,
            process.state.letter(),
            process.threads.len()
        );
        if threads {
            for thread in process.threads.iter().filter(|thread| thread.tid != process.pid) {
                println!("{:>7} {:>7} {:>7} {:>6} {} {:>4} {}", thread.tid, thread.inner_tid, "", "", thread.state.letter(), "", plain(&thread.name));
            }
        }
    }
    for doubt in &answer.doubts {
        println!("DOUBT: {doubt}");
    }
}

fn keep(path: &str, size: u64, whole: bool, memory: &Memory) -> Result<()> {
    let failed = |error: std::io::Error| Error::Source(format!("{path}: {error}"));
    let pages = memory.read_so_far();
    write_pages(BufWriter::new(File::create(path).map_err(failed)?), size, whole, pages.iter().map(|(offset, page)| (*offset, &**page))).map_err(failed)
}

fn dump(machine: &str, path: &str, options: &Options) -> Result<bool> {
    let mut opened = open(machine, options)?;
    let failed = |error: std::io::Error| Error::Source(format!("{path}: {error}"));
    let file = File::create(path).map_err(failed)?;
    let size = opened.source.size();
    file.set_len(size).map_err(failed)?;
    let mut group = vec![0; 256 * PAGE as usize];
    let mut kept = 0u64;
    let result = (|| {
        use std::os::unix::fs::FileExt;
        for from in (0..size).step_by(group.len()) {
            let group = &mut group[..(size - from).min(256 * PAGE) as usize];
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
    if let Some(held) = opened.held {
        held.resume()?;
    }
    result?;
    eprintln!("{kept} pages of {} hold something; {}, {:.1} s in all", size / PAGE, opened.paused, opened.since.elapsed().as_secs_f64());
    Ok(true)
}
