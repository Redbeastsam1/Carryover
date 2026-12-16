//! Backup-first filesystem operations. All game paths are relative to
//! explicitly registered roots. Only the snapshot store uses app data.
use cap_std::fs::Dir;
use carryover_types::*;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    io,
    path::{Path, PathBuf},
};

mod paths;
use paths::*;
mod retry;
use retry::retry_io;
mod atomic;
use atomic::{digest, hash, publish, DigestInfo};

fn bad(reason: impl Into<String>) -> io::Error {
    io::Error::other(reason.into())
}
fn verification(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}
fn failure(e: impl std::fmt::Display) -> EngineError {
    EngineError::Failed(e.to_string())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum State {
    Planned,
    Pending,
    Applied,
    Undone,
}

impl State {
    fn needs_undo(self) -> bool {
        matches!(self, Self::Pending | Self::Applied)
    }
}

#[derive(Debug, Serialize, Deserialize)]
struct Record {
    action_id: String,
    kind: String,
    destination: PathBuf,
    directory: bool,
    existed_before: bool,
    before: Option<DigestInfo>,
    after: Option<DigestInfo>,
    backup_file: Option<PathBuf>,
    state: State,
    #[serde(skip)]
    input: Input,
}

#[derive(Debug, Default)]
enum Input {
    #[default]
    None,
    File(PathBuf),
    Bytes(Vec<u8>),
    Download {
        url: String,
        sha: String,
        size: u64,
    },
    Retire(String),
}

#[derive(Serialize, Deserialize)]
struct Manifest {
    #[serde(default)]
    has_destination_summary: bool,
    #[serde(default)]
    new_root: Option<PathBuf>,
    id: String,
    created_at_unix_secs: u64,
    fingerprint: String,
    source_root: PathBuf,
    destination_root: PathBuf,
    destination_id: String,
    records: Vec<Record>,
    completed: Vec<String>,
    failed: Vec<FailedAction>,
    created_dirs: Vec<PathBuf>,
}

fn registered(instances: &[Instance], id: &str) -> io::Result<PathBuf> {
    let mut matches = instances.iter().filter(|i| i.id == id);
    let item = matches.next().ok_or_else(|| bad("unknown instance"))?;
    if matches.next().is_some() {
        return Err(bad("ambiguous instance ID"));
    }
    root(&item.root)
}

mod prepare;
pub use prepare::{jar_path, NEW_PARENT};
impl Record {
    fn output_bytes(&self) -> u64 {
        match &self.input {
            Input::Download { size, .. } => *size,
            _ => self.after.as_ref().map_or(0, |d| d.bytes),
        }
    }
}
use prepare::prepare;

/// Compute from the immutable plan and observed trees. Never trust the caller's digest.
pub fn fingerprint(instances: &[Instance], plan: &Plan) -> Result<String, EngineError> {
    prepare(instances, plan)
        .map(|v| v.fingerprint)
        .map_err(failure)
}

mod store;
pub use store::Store;
mod execute;
mod undo;

/// Blocking event sink. The engine supplies a Tokio channel on a blocking worker.
pub trait Events {
    fn emit(&self, event: Event);
    fn cancelled(&self) -> bool;
    fn download(
        &self,
        _url: &str,
        _size: u64,
        _write: &mut dyn FnMut(&[u8]) -> io::Result<()>,
    ) -> io::Result<()> {
        Err(bad("no download client"))
    }
    fn boundary(&self) {}
    fn stop_requested(&self) -> bool {
        self.cancelled()
    }
    fn start(&self, _actions: u64, _bytes: u64) {}
}

fn check_cancel(events: &dyn Events) -> io::Result<()> {
    if events.cancelled() {
        Err(bad("cancelled"))
    } else {
        Ok(())
    }
}

fn game_locks(dir: &Dir, events: &dyn Events) -> io::Result<Vec<std::fs::File>> {
    locks(dir).map_err(|e| {
        events.emit(Event::Warning(Warning::GameRunning));
        bad(format!("session lock unavailable: {e}"))
    })
}

fn progress(events: &dyn Events, id: &str, unit: ProgressUnit, done: u64, total: u64) {
    events.emit(Event::Progress {
        bytes_done: 0,
        action_id: id.to_owned(),
        unit,
        done,
        total,
    });
}

fn report(id: &str) -> Report {
    Report {
        snapshot_id: Some(id.into()),
        completed: vec![],
        failed: vec![],
        resolved_destinations: BTreeMap::new(),
    }
}

#[cfg(test)]
mod tests;

/// Read a prospective mod target without following links.
pub fn jar_exists(root_path: &Path, path: &Path) -> Result<bool, EngineError> {
    let dir = anchor(&root(root_path).map_err(failure)?).map_err(failure)?;
    Ok(inspect(&dir, path).map_err(failure)?.is_some())
}
