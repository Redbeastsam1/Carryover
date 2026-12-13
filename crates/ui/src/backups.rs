use crate::{review, SnapshotRow};
use carryover_types::{Instance, SnapshotInfo};
use std::{collections::HashMap, path::Path, process::Command};

// Format on a blocking worker using the host's time zone (including historical DST).
// Only numeric timestamps are passed, never snapshot names or paths.
fn local_time(seconds: u64) -> String {
    #[cfg(windows)]
    let output=Command::new("powershell.exe").args(["-NoProfile","-NonInteractive","-Command",
        &format!("[DateTimeOffset]::FromUnixTimeSeconds({seconds}).ToLocalTime().ToString('yyyy-MM-dd HH:mm:ss zzz')")]).output();
    #[cfg(not(windows))]
    let output = {
        let mut date = Command::new("date");
        if cfg!(any(
            target_os = "macos",
            target_os = "freebsd",
            target_os = "openbsd",
            target_os = "netbsd"
        )) {
            date.arg("-r").arg(seconds.to_string());
        } else {
            date.arg("-d").arg(format!("@{seconds}"));
        }
        date.arg("+%d %b %Y · %H:%M:%S %Z").output()
    };
    output
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| format!("Unix time {seconds}"))
}

pub fn snapshot_path(
    s: &SnapshotInfo,
    instances: &[Instance],
    new_parent: Option<&Path>,
    known_paths: &HashMap<String, String>,
) -> String {
    if let Some(inst) = instances.iter().find(|i| i.id == s.name) {
        return review::path(&inst.root);
    }
    if let Some(path) = known_paths.get(&s.id) {
        if !path.is_empty() {
            return path.clone();
        }
    }
    if let Some(parent) = new_parent {
        return review::path(parent);
    }
    s.name.clone()
}

pub fn rows(
    snapshots: Vec<SnapshotInfo>,
    instances: &[Instance],
    new_parent: Option<&Path>,
    known_paths: &HashMap<String, String>,
) -> Vec<SnapshotRow> {
    snapshots
        .into_iter()
        .map(|s| {
            let path = snapshot_path(&s, instances, new_parent, known_paths);
            let destination = instances
                .iter()
                .find(|i| i.id == s.name)
                .map(|i| i.name.clone())
                .unwrap_or(s.name);
            SnapshotRow {
                id: s.id.into(),
                destination: destination.into(),
                path: path.into(),
                date: local_time(s.created_at_unix_secs).into(),
                counts: format!(
                    "{} completed · {} failed",
                    s.completed_count, s.failed_count
                )
                .into(),
                sizes: format!(
                    "{} backed up · {} written",
                    review::size(s.backup_bytes.into()),
                    review::size(s.written_bytes.into())
                )
                .into(),
                has_failures: s.failed_count > 0,
                can_undo: s.can_undo,
            }
        })
        .collect()
}
