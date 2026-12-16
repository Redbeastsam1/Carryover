use carryover_types::*;
use directories::BaseDirs;
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

const MAX_LOG_BYTES: u64 = 64 * 1024;
const MAX_LINES: usize = 100;

#[derive(Clone)]
pub(super) struct Log {
    dir: PathBuf,
}

const COMMANDS: &[&str] = &[
    "instances",
    "minecraft_versions",
    "mods",
    "check_updates",
    "detect",
    "plan",
    "analyze",
    "config_diff",
    "settings",
    "execute",
    "undo",
    "snapshots",
    "delete_snapshot",
];

pub(super) fn command_label(cmd: &EngineCommand) -> Option<&'static str> {
    Some(match cmd {
        EngineCommand::Instances => "instances",
        EngineCommand::ListMinecraftVersions => "minecraft_versions",
        EngineCommand::Mods { .. } => "mods",
        EngineCommand::CheckModUpdates { .. } => "check_updates",
        EngineCommand::Detect { .. } => "detect",
        EngineCommand::Plan(_) => "plan",
        EngineCommand::Analyze { .. } => "analyze",
        EngineCommand::ConfigDiff { .. } => "config_diff",
        EngineCommand::GetSettings | EngineCommand::SetSettings(_) => "settings",
        EngineCommand::Execute { .. } => "execute",
        EngineCommand::Undo { .. } => "undo",
        EngineCommand::ListSnapshots => "snapshots",
        EngineCommand::DeleteSnapshot { .. } => "delete_snapshot",
        EngineCommand::Cancel { .. } | EngineCommand::Diagnostics => return None,
    })
}

impl Log {
    pub(super) fn default_location(instances: &[Instance]) -> Option<Self> {
        let dirs = BaseDirs::new()?;
        let base = dirs.state_dir().unwrap_or_else(|| dirs.data_local_dir());
        let dir = base.join("carryover").join("diagnostics");
        let root = canonical_future(&dir)?;
        for item in instances {
            let game = canonical_future(&item.root)?;
            if root.starts_with(&game) || game.starts_with(&root) {
                return None;
            }
        }
        Some(Self { dir })
    }

    pub(super) fn record(&self, label: Option<&str>, success: bool) {
        if let Some(label) = label {
            let _ = self.append(label, success);
        }
    }

    fn append(&self, label: &str, success: bool) -> io::Result<()> {
        fs::create_dir_all(&self.dir)?;
        let lock = self.dir.join("lock");
        reject_special(&lock)?;
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(lock)?;
        lock.try_lock().map_err(io::Error::from)?;
        let active = self.dir.join("events.log");
        let archived = self.dir.join("events.previous.log");
        reject_special(&active)?;
        reject_special(&archived)?;
        let status = if success { "completed" } else { "failed" };
        let line = format!("{label} {status}\n");
        if fs::metadata(&active).is_ok_and(|m| m.len() + line.len() as u64 > MAX_LOG_BYTES) {
            match fs::remove_file(&archived) {
                Ok(()) => {}
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(e),
            }
            fs::rename(&active, &archived)?;
        }
        OpenOptions::new()
            .create(true)
            .append(true)
            .open(active)?
            .write_all(line.as_bytes())
    }

    fn recent(&self) -> Vec<String> {
        let mut lines = vec![];
        for basename in ["events.previous.log", "events.log"] {
            let file = self.dir.join(basename);
            if reject_special(&file).is_err() {
                continue;
            }
            let Ok(file) = File::open(file) else {
                continue;
            };
            let mut text = String::new();
            if file.take(MAX_LOG_BYTES).read_to_string(&mut text).is_err() {
                continue;
            }
            // Keep only the fixed records this application emits. Old or externally
            // edited records can contain instance names, paths or credentials.
            lines.extend(
                text.lines()
                    .filter(|s| {
                        s.split_once(' ').is_some_and(|(label, status)| {
                            COMMANDS.contains(&label) && matches!(status, "completed" | "failed")
                        })
                    })
                    .map(str::to_owned),
            );
        }
        if lines.len() > MAX_LINES {
            lines.drain(..lines.len() - MAX_LINES);
        }
        lines
    }
}

fn reject_special(path: &Path) -> io::Result<()> {
    match path.symlink_metadata() {
        Ok(m) if m.is_file() => Ok(()),
        Ok(_) => Err(io::Error::other("unexpected diagnostics file type")),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

fn canonical_future(path: &Path) -> Option<PathBuf> {
    for ancestor in path.ancestors() {
        if let Ok(root) = ancestor.canonicalize() {
            return Some(root.join(path.strip_prefix(ancestor).ok()?));
        }
        if ancestor.try_exists().ok()? {
            return None;
        }
    }
    None
}

pub(super) fn report(instances: &[Instance], log: Option<&Log>) -> DiagnosticsResult {
    let count = |launcher| {
        instances
            .iter()
            .filter(|i| i.launcher == launcher && i.id != backup::NEW_PARENT)
            .count()
    };
    let mut text = format!(
        "Carryover {}\nOS: {}\nHome: ~\nPrism: {}\nVanilla: {}\nFolders: {}\n",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        count(Launcher::Prism),
        count(Launcher::Vanilla),
        count(Launcher::Folder),
    );
    if let Some(log) = log {
        for line in log.recent() {
            text.push_str(&line);
            text.push('\n');
        }
    }
    // All dynamic text is either a count or matched against the fixed vocabulary.
    debug_assert!(text.len() <= MAX_LOG_BYTES as usize);
    DiagnosticsResult { text }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rotates_and_excludes_paths_and_tokens() {
        let tmp = tempfile::tempdir().unwrap();
        let log = Log {
            dir: tmp.path().to_owned(),
        };
        let path = tmp.path().join("events.log");
        let previous = tmp.path().join("events.previous.log");
        fs::write(&path, "mods completed\n".repeat(5000)).unwrap();
        log.append("config_diff", false).unwrap();
        assert!(previous.is_file());
        let result = report(&[], Some(&log));
        assert!(result.text.ends_with("config_diff failed\n"));
        assert_eq!(result.text.lines().count(), 106);
        fs::write(path, "plan /home/example/token=secret\n").unwrap();
        let result = report(&[], Some(&log));
        assert!(!result.text.contains("secret"));
        assert!(!result.text.contains("/home/"));
    }
}
