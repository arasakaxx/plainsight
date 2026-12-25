//! Holds a machine still while it is read, and lets it go again whatever
//! happens to this program.

use std::process::{Child, Command, Stdio};
use std::time::Duration;

use plainsight_core::{Error, Result};

pub fn vx(arguments: &[&str]) -> Result<serde_json::Value> {
    let output = Command::new("vx")
        .args(arguments)
        .arg("--json")
        .stdin(Stdio::null())
        .output()
        .map_err(|error| Error::Source(format!("vx could not be run: {error}")))?;
    if !output.status.success() {
        let why = String::from_utf8_lossy(&output.stderr);
        return Err(Error::Source(format!("vx {}: {}", arguments.join(" "), why.trim())));
    }
    serde_json::from_slice(&output.stdout).map_err(|error| Error::Source(format!("vx {}: {error}", arguments.join(" "))))
}

pub struct Machine {
    pub id: String,
    pub name: String,
    pub phase: String,
    /// `oci`, with virtax's kernel, or `efi`, with one of its own.
    pub kind: String,
    /// How many guest services it has.
    pub services: usize,
}

/// The machines of the cluster.
pub fn machines() -> Result<Vec<Machine>> {
    let list = vx(&["machine", "list"])?;
    let text = |machine: &serde_json::Value, key: &str| machine.get(key).and_then(|v| v.as_str()).unwrap_or_default().to_owned();
    let all = list.get("machines").and_then(|machines| machines.as_array());
    let all = all.ok_or_else(|| Error::Source("vx machine list answered in a form that is not known".into()))?;
    Ok(all
        .iter()
        .map(|machine| Machine {
            id: text(machine, "id"),
            name: text(machine, "name"),
            phase: text(machine, "phase"),
            kind: text(&machine["shape"], "kind"),
            services: machine.pointer("/inside/services").and_then(|services| services.as_array()).map_or(0, Vec::len),
        })
        .collect())
}

/// Finds a machine by its id or its name.
pub fn find(wanted: &str) -> Result<Machine> {
    let mut found = machines()?
        .into_iter()
        .filter(|machine| machine.id == wanted || machine.name == wanted);
    match (found.next(), found.next()) {
        (Some(machine), None) => Ok(machine),
        (None, _) => Err(Error::Source(format!("there is no machine {wanted}"))),
        (Some(_), Some(_)) => Err(Error::Source(format!("more than one machine is called {wanted}: give its id"))),
    }
}

/// A machine this program paused. It is resumed when this is dropped; when
/// this program dies first, or takes longer than `most`, a watchdog of its
/// own process resumes it.
pub struct Held {
    watchdog: Child,
}

impl Held {
    /// Pauses the machine, unless it is not running: one that someone else
    /// paused stays theirs, and is not resumed.
    pub fn pause(machine: &Machine, most: Duration) -> Result<Option<Self>> {
        if machine.phase != "running" {
            return Ok(None);
        }
        // The watchdog comes first, so that there is no moment at which the
        // machine is paused and nothing would resume it. It waits for its
        // input to end, or for the time to pass; it only starts to matter
        // once it has been told that the pause was asked for.
        let watchdog = Command::new(std::env::current_exe().map_err(|error| Error::Source(error.to_string()))?)
            .args(["watchdog", &machine.id, &most.as_millis().to_string()])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .map_err(|error| Error::Source(format!("the watchdog could not be started: {error}")))?;
        let mut held = Self { watchdog };
        match vx(&["machine", "pause", &machine.id, "--wait"]) {
            Ok(_) => Ok(Some(held)),
            Err(error) => {
                // Refused for its phase, it was paused or stopped by someone
                // else meanwhile, and is theirs. After any other failure it
                // may have been paused all the same, so it is resumed.
                if error.to_string().contains("in the phase it is in") {
                    let _ = held.watchdog.kill();
                }
                Err(error)
            }
        }
    }

    /// Resumes the machine. Fails when that did not work, and when the
    /// machine had been let go already because its time was up: then what was
    /// read last was read while it ran.
    pub fn resume(mut self) -> Result<()> {
        drop(self.watchdog.stdin.take());
        match self.watchdog.wait() {
            Ok(status) if status.success() => Ok(()),
            Ok(status) if status.code() == Some(TIME_UP.into()) => Err(Error::Source(
                "the machine was let go before the reading was done, as it had been held for as long as is allowed: what was read is not of one moment".into(),
            )),
            _ => Err(Error::Source("the machine may still be paused: see vx machine get, and vx machine resume".into())),
        }
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        drop(self.watchdog.stdin.take());
        let _ = self.watchdog.wait();
    }
}

/// How the watchdog's process ends when it resumed the machine unasked.
pub const TIME_UP: u8 = 4;

/// What the watchdog's process does: resumes the machine once its input ends
/// or the time is up, and says whether it was the latter.
pub fn watch(machine: &str, most: Duration) -> Result<bool> {
    // Its own session, so that Ctrl-C in the terminal does not end it too.
    // SAFETY: no pointers; it fails harmlessly when it already leads a group.
    unsafe { libc::setsid() };
    let mut input = libc::pollfd { fd: 0, events: libc::POLLIN, revents: 0 };
    let limit = i32::try_from(most.as_millis()).unwrap_or(i32::MAX);
    // SAFETY: one pollfd, which lives through the call.
    let time_up = unsafe { libc::poll(&mut input, 1, limit) } == 0;
    for _ in 0..5 {
        // Asked for first and waited for after, to not wait for one answer
        // more than it takes; which way is the shorter is measured in
        // evidence/capture-cost.sh.
        let asked = if std::env::var_os("PLAINSIGHT_RESUME_WAITS").is_some() {
            vx(&["machine", "resume", machine, "--wait"])
        } else {
            vx(&["machine", "resume", machine]).and_then(|_| running(machine))
        };
        match asked {
            Ok(_) => return Ok(time_up),
            // Already resumed, or never paused.
            Err(_) if find(machine).is_ok_and(|now| now.phase == "running") => return Ok(time_up),
            Err(error) => eprintln!("plainsight: {error}"),
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    Err(Error::Source(format!("{machine} could not be resumed: vx machine resume {machine}")))
}

/// Waits until the machine is said to run.
fn running(machine: &str) -> Result<serde_json::Value> {
    for _ in 0..200 {
        if find(machine)?.phase == "running" {
            return Ok(serde_json::Value::Null);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    Err(Error::Source(format!("{machine} was asked to resume and does not")))
}
