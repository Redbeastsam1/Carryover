use crate::{review, SnapshotRow};
use carryover_types::{Instance, SnapshotInfo};
use std::{path::Path, process::Command};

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

pub fn snapshot_path<'a>(snapshot: &'a SnapshotInfo, _instances: &[Instance]) -> Option<&'a Path> {
    snapshot
        .destination_root
        .as_deref()
        .filter(|path| path.is_absolute())
}

pub fn rows(snapshots: Vec<SnapshotInfo>, instances: &[Instance]) -> Vec<SnapshotRow> {
    snapshots
        .into_iter()
        .map(|s| {
            let path = snapshot_path(&s, instances)
                .map(review::path)
                .unwrap_or_default();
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
                created_new_instance: s.created_new_instance,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_destination_uses_v08_path_and_disables_legacy_snapshots() {
        let mut snapshot = SnapshotInfo {
            id: "example".into(),
            name: "removed".into(),
            destination_root: Some("/tmp/created/.minecraft".into()),
            created_new_instance: true,
            created_at_unix_secs: 0,
            completed_count: 1,
            failed_count: 0,
            backup_bytes: 0,
            written_bytes: 0,
            can_undo: true,
        };
        assert_eq!(
            snapshot_path(&snapshot, &[]),
            Some(Path::new("/tmp/created/.minecraft"))
        );
        let result = rows(vec![snapshot.clone()], &[]);
        assert!(result[0].created_new_instance);
        assert_eq!(result[0].path, "/tmp/created/.minecraft");
        snapshot.destination_root = None;
        let legacy = rows(vec![snapshot], &[]);
        assert!(legacy[0].path.is_empty());
    }
}
