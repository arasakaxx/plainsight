//! The other end of `plainsight-broker`: a machine's pages, asked for one
//! group at a time.

use std::collections::BTreeMap;
use std::io::{BufReader, Read, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

use plainsight_core::mem::{PAGE, Page, PhysMem};
use plainsight_core::{Error, Result};

pub struct Region {
    pub name: String,
    pub own: String,
    pub size: u64,
}

pub struct Broker {
    child: Child,
    input: Option<ChildStdin>,
    output: BufReader<ChildStdout>,
    pub regions: Vec<Region>,
}

fn failed(error: std::io::Error) -> Error {
    Error::Source(format!("the broker went away: {error}"))
}

fn command() -> Result<Command> {
    let program = std::env::current_exe()
        .ok()
        .and_then(|path| Some(path.parent()?.join("plainsight-broker")))
        .ok_or_else(|| Error::Source("cannot tell where this program is".into()))?;
    let mut command = Command::new("sudo");
    command.arg("--").arg(program);
    Ok(command)
}

/// What one machine's memory lies over, as the worker last wrote it down.
#[derive(Clone, PartialEq, Eq)]
pub struct Layers {
    pub region: String,
    /// The layers it shares, from the bottom.
    pub under: Vec<String>,
    pub own: String,
    /// Whether that is all the record has on the machine.
    pub sure: bool,
}

/// The layers of every machine on this worker, by its id. The record is
/// virtax's own and not made for others: it is only a hint, compared with
/// what the host module says before it is used, and a machine whose entry is
/// not of the form known is left out.
pub fn layers() -> Result<BTreeMap<String, Layers>> {
    let output = command()?.arg("--layers").stdin(Stdio::null()).output().map_err(|error| Error::Source(format!("sudo: {error}")))?;
    if !output.status.success() {
        return Err(Error::Source(String::from_utf8_lossy(&output.stderr).trim().to_owned()));
    }
    parse(&output.stdout)
}

fn parse(record: &[u8]) -> Result<BTreeMap<String, Layers>> {
    let record: BTreeMap<String, serde_json::Value> =
        serde_json::from_slice(record).map_err(|error| Error::Source(format!("the worker's record is not of the form known: {error}")))?;
    let one = |machine: &serde_json::Value| -> Option<Layers> {
        // Only what the worker is sure of is used. A machine with more than
        // that on record is read whole.
        let all = machine.get("regions")?.as_array()?;
        let sure: Vec<_> = all.iter().filter(|region| region.get("unsure").is_none_or(|unsure| unsure == false)).collect();
        let [region] = sure.as_slice() else { return None };
        if region.get("at")?.as_u64()? != 0 {
            return None;
        }
        let text = |value: &serde_json::Value| value.as_str().map(str::to_owned);
        Some(Layers {
            region: text(region.get("name")?)?,
            under: region.get("under")?.as_array()?.iter().map(text).collect::<Option<_>>()?,
            own: text(region.get("own")?)?,
            sure: all.len() == 1,
        })
    };
    Ok(record.iter().filter_map(|(id, machine)| Some((id.clone(), one(machine)?))).collect())
}

impl Broker {
    /// Starts the broker for one machine, as root through sudo.
    pub fn start(machine: &str) -> Result<Self> {
        let mut child = command()?
            .arg(machine)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .map_err(|error| Error::Source(format!("sudo: {error}")))?;
        let input = child.stdin.take();
        let mut output = BufReader::with_capacity(1 << 20, child.stdout.take().expect("it was piped"));
        let mut regions = Vec::new();
        let first = take(&mut output).map_err(|_| Error::Source("plainsight-broker did not start: it has to lie next to plainsight, and you need to be allowed to run it with sudo".into()))?;
        for _ in 0..u32::from_le_bytes(first) {
            let (name, own): ([u8; 64], [u8; 64]) = (take(&mut output)?, take(&mut output)?);
            regions.push(Region { name: text(&name), own: text(&own), size: u64::from_le_bytes(take(&mut output)?) });
        }
        Ok(Self { child, input, output, regions })
    }

    fn ask(&mut self, kind: u8, region: u32, from: u64, pages: u32) -> Result<()> {
        let mut question = [0; 17];
        question[0] = kind;
        question[1..5].copy_from_slice(&region.to_le_bytes());
        question[5..13].copy_from_slice(&from.to_le_bytes());
        question[13..17].copy_from_slice(&pages.to_le_bytes());
        let input = self.input.as_mut().expect("it is open until dropped");
        input.write_all(&question).and_then(|()| input.flush()).map_err(failed)
    }

    fn answered(&mut self) -> Result<()> {
        let [answer] = take(&mut self.output)?;
        if answer != 0 {
            let length = u32::from_le_bytes(take(&mut self.output)?).min(4096);
            let mut why = vec![0; length as usize];
            self.output.read_exact(&mut why).map_err(failed)?;
            return Err(Error::Source(String::from_utf8_lossy(&why).into_owned()));
        }
        Ok(())
    }

    pub fn read(&mut self, region: u32, from: u64, into: &mut [u8]) -> Result<()> {
        self.ask(1, region, from, (into.len() as u64 / PAGE) as u32)?;
        self.answered()?;
        self.output.read_exact(into).map_err(failed)
    }

    /// Single pages, all asked for before the first answer is taken: the
    /// broker then has not to wait for the next question.
    pub fn read_many(&mut self, region: u32, offsets: &[u64], each: &mut dyn FnMut(u64, &Page)) -> Result<()> {
        /// Their questions fit in a pipe, so that neither side waits for the
        /// other to read.
        const AT_ONCE: usize = 1024;
        let mut page = [0; PAGE as usize];
        for some in offsets.chunks(AT_ONCE) {
            some.iter().try_for_each(|from| self.ask(1, region, *from, 1))?;
            // Every answer is taken, also after one that was refused.
            let mut refused = None;
            for from in some {
                match self.answered() {
                    Ok(()) => {
                        self.output.read_exact(&mut page).map_err(failed)?;
                        each(*from, &page);
                    }
                    Err(error) => refused = refused.or(Some(error)),
                }
            }
            if let Some(error) = refused {
                return Err(error);
            }
        }
        Ok(())
    }

    /// The runs of pages in the region's own layer: from where, how long.
    pub fn holds(&mut self, region: u32) -> Result<Vec<(u64, u64)>> {
        self.ask(2, region, 0, 0)?;
        self.answered()?;
        let count = u32::from_le_bytes(take(&mut self.output)?);
        (0..count).map(|_| Ok((u64::from_le_bytes(take(&mut self.output)?), u64::from_le_bytes(take(&mut self.output)?)))).collect()
    }
}

impl Drop for Broker {
    fn drop(&mut self) {
        drop(self.input.take());
        let _ = self.child.wait();
    }
}

fn take<const N: usize>(from: &mut impl Read) -> Result<[u8; N]> {
    let mut bytes = [0; N];
    from.read_exact(&mut bytes).map_err(failed)?;
    Ok(bytes)
}

fn text(name: &[u8; 64]) -> String {
    String::from_utf8_lossy(name.split(|b| *b == 0).next().unwrap_or_default()).into_owned()
}

/// A running or paused machine's memory. A machine that has grown has more
/// than one region; which lies where is not in what the module lists, so only
/// a machine of one is read.
pub struct Live(Broker);

impl Live {
    pub fn new(broker: Broker) -> Result<Self> {
        match broker.regions.as_slice() {
            [_] => Ok(Self(broker)),
            [] => Err(Error::Source("the machine has no memory on this worker: it is stopped, hibernated, or runs on another".into())),
            more => Err(Error::Source(format!("the machine's memory is in {} regions, which is not supported yet", more.len()))),
        }
    }
}

impl Live {
    /// The runs of pages in the machine's own layer; none when the record and
    /// the host module disagree on which layer that is, as they do for a
    /// moment after a capture.
    pub fn own(&mut self, layers: &Layers) -> Result<Option<Vec<(u64, u64)>>> {
        let region = &self.0.regions[0];
        if (&region.name, &region.own) != (&layers.region, &layers.own) {
            return Ok(None);
        }
        self.0.holds(0).map(Some)
    }
}

impl PhysMem for Live {
    fn size(&self) -> u64 {
        self.0.regions[0].size
    }
    fn page(&mut self, offset: u64, into: &mut Page) -> Result<()> {
        self.0.read(0, offset, into)
    }
    fn pages(&mut self, offset: u64, into: &mut [u8]) -> Result<()> {
        // As many as the broker takes at once.
        for (n, some) in into.chunks_mut(64 * PAGE as usize).enumerate() {
            self.0.read(0, offset + n as u64 * 64 * PAGE, some)?;
        }
        Ok(())
    }
    fn many(&mut self, offsets: &[u64], each: &mut dyn FnMut(u64, &Page)) -> Result<()> {
        self.0.read_many(0, offsets, each)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_record_is_read_and_what_is_not_sure_is_said() {
        // The second has an entry marked as not sure, next to one that is.
        let record = br#"{
            "mch_a": {"regions": [{"name": "region-9", "at": 0, "size": 4096, "under": ["l1", "l2"], "own": "a.1"}], "taps": []},
            "mch_b": {"regions": [{"name": "region-7", "at": 0, "size": 4096, "under": [], "own": "b.1", "unsure": true},
                                  {"name": "region-8", "at": 0, "size": 4096, "under": ["l1"], "own": "b.2"}]},
            "mch_c": {"regions": [{"name": "region-3", "at": 0, "size": 4096, "under": [], "own": "c.1"},
                                  {"name": "region-4", "at": 4096, "size": 4096, "under": [], "own": "c.2"}]},
            "mch_d": {"regions": [{"name": 7}]},
            "mch_e": 5}"#;
        let layers = parse(record).unwrap();
        assert_eq!(layers.keys().collect::<Vec<_>>(), ["mch_a", "mch_b"]);
        assert!(layers["mch_a"].sure && layers["mch_a"].under == ["l1", "l2"]);
        assert!(!layers["mch_b"].sure && layers["mch_b"].own == "b.2");
        assert!(parse(b"[]").is_err());
    }
}
