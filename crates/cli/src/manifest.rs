//! What was inside a machine at the moment a point of it was captured.

use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;

use plainsight_core::snapshot::Snapshot;
use plainsight_core::{Error, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::hold::vx;
use crate::read::How;

pub const HASH: &str = "plainsight.manifest";
pub const OF: &str = "plainsight.of";

#[derive(Debug, Serialize, Deserialize)]
pub struct Manifest {
    /// The version of this form.
    pub plainsight: u32,
    pub point: String,
    pub machine: String,
    pub machine_name: String,
    /// In seconds since 1970.
    pub taken: u64,
    /// The layers a machine started from the point lies over, from the
    /// bottom; not known when the worker's record could not be used.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layers: Option<Vec<String>>,
    pub how: How,
    #[serde(flatten)]
    pub snapshot: Snapshot,
}

fn folder() -> Result<PathBuf> {
    let set = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty()).map(PathBuf::from);
    set("PLAINSIGHT_MANIFESTS")
        .or_else(|| Some(set("XDG_DATA_HOME").or_else(|| Some(set("HOME")?.join(".local/share")))?.join("plainsight/manifests")))
        .ok_or_else(|| Error::Source("there is no HOME to keep manifests in: set PLAINSIGHT_MANIFESTS".into()))
}

fn hash(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|byte| format!("{byte:02x}")).collect()
}

fn labels(point: &serde_json::Value) -> Vec<(String, String)> {
    let labels = point.pointer("/labels").and_then(|labels| labels.as_object());
    labels.into_iter().flatten().filter_map(|(key, value)| Some((key.clone(), value.as_str()?.to_owned()))).collect()
}

impl Manifest {
    /// Writes the manifest to a file named by its hash, and says so on the
    /// point unless told not to.
    pub fn keep(&self, label: bool) -> Result<PathBuf> {
        let bytes = serde_json::to_vec_pretty(self).map_err(|error| Error::Source(error.to_string()))?;
        let (folder, hash) = (folder()?, hash(&bytes));
        let path = folder.join(format!("{hash}.json"));
        let part = folder.join(format!("{hash}.part"));
        std::fs::create_dir_all(&folder)
            // Command lines can hold secrets: only the user may read it.
            .and_then(|()| std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&part)?.write_all(&bytes))
            .and_then(|()| std::fs::rename(&part, &path))
            .map_err(|error| Error::Source(format!("{}: {error}", path.display())))?;
        if label {
            // An update replaces every label: those there are given again.
            let mut all = labels(&vx(&["point", "get", &self.point])?);
            all.retain(|(key, _)| key != HASH && key != OF);
            all.extend([(HASH.into(), hash), (OF.into(), self.point.clone())]);
            let all: Vec<String> = all.into_iter().map(|(key, value)| format!("{key}={value}")).collect();
            let mut arguments = vec!["point", "update", &self.point];
            for one in &all {
                arguments.extend(["--label", one]);
            }
            vx(&arguments)?;
        }
        Ok(path)
    }

    /// The manifest of a point, by the point's label, or without one by
    /// looking through those kept here.
    pub fn of(point: &str) -> Result<Self> {
        let answer = vx(&["point", "get", point])?;
        let labels = labels(&answer);
        let label = |name: &str| labels.iter().find(|(key, _)| key == name).map(|(_, value)| value.as_str());
        let folder = folder()?;
        if let Some(wanted) = label(HASH) {
            if label(OF) != Some(point) {
                return Err(Error::Source(format!("{point} carries the manifest of another point, {}", label(OF).unwrap_or("unnamed"))));
            }
            if wanted.len() != 64 || !wanted.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                return Err(Error::Source(format!("the label {HASH} of {point} is not a hash")));
            }
            let path = folder.join(format!("{wanted}.json"));
            let bytes = std::fs::read(&path).map_err(|error| Error::Source(format!("the manifest is not on this computer: {}: {error}", path.display())))?;
            if hash(&bytes) != wanted {
                return Err(Error::Source(format!("{} was changed after it was written", path.display())));
            }
            return Self::parse(&bytes, point);
        }
        for entry in std::fs::read_dir(&folder).into_iter().flatten().flatten() {
            if let Ok(bytes) = std::fs::read(entry.path())
                && entry.file_name().to_str().and_then(|name| name.strip_suffix(".json")) == Some(&hash(&bytes))
                && let Ok(manifest) = Self::parse(&bytes, point)
            {
                return Ok(manifest);
            }
        }
        Err(Error::Source(format!("{point} has no manifest: it was not captured with plainsight capture")))
    }

    fn parse(bytes: &[u8], point: &str) -> Result<Self> {
        let manifest: Self = serde_json::from_slice(bytes).map_err(|error| Error::Source(format!("the manifest cannot be read: {error}")))?;
        if manifest.plainsight != 1 {
            return Err(Error::Source(format!("the manifest is of form {}, which this version does not know", manifest.plainsight)));
        }
        if manifest.point != point {
            return Err(Error::Source(format!("the manifest is of {}, not of {point}", manifest.point)));
        }
        Ok(manifest)
    }
}
