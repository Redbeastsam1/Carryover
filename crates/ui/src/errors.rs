use std::path::Path;

use carryover_types::{EngineError, FailedAction, FailureKind};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FriendlyError {
    pub summary: String,
    pub details: String,
}

fn detected_home() -> Option<String> {
    directories::BaseDirs::new()
        .map(|d| d.home_dir().to_string_lossy().into_owned())
        .or_else(|| std::env::var("HOME").ok())
        .or_else(|| std::env::var("USERPROFILE").ok())
        .filter(|s| !s.is_empty())
}

pub fn redact_home(text: &str) -> String {
    let home = detected_home();
    redact_home_with(text, home.as_deref().map(Path::new))
}

pub fn redact_home_with(text: &str, home: Option<&Path>) -> String {
    let Some(home) = home else {
        return text.to_owned();
    };
    let raw_home = home.to_string_lossy();
    let trimmed = raw_home.trim_end_matches(['/', '\\']);
    if trimmed.is_empty() {
        return text.to_owned();
    }

    let mut result = redact_variant(text, trimmed);
    if trimmed.contains('\\') {
        let forward = trimmed.replace('\\', "/");
        result = redact_variant(&result, &forward);
    }
    result
}

fn redact_variant(text: &str, needle: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(pos) = rest.find(needle) {
        let (before, after_start) = rest.split_at(pos);
        let tail = &after_start[needle.len()..];
        let boundary = tail.is_empty()
            || tail.starts_with(['/', '\\', ' ', '"', '\'', ':', ',', ';', ')', ']']);
        out.push_str(before);
        if boundary {
            out.push('~');
        } else {
            out.push_str(needle);
        }
        rest = tail;
    }
    out.push_str(rest);
    out
}

fn disk_space_summary(lower: &str, msg: &str) -> String {
    // Preserve explicit "needs X, has Y" figures when supplied in backend messages.
    if let (Some(needs_idx), Some(has_idx)) = (lower.find("needs "), lower.find("has ")) {
        if has_idx > needs_idx {
            let needs_part = msg[needs_idx + "needs ".len()..has_idx]
                .trim()
                .trim_end_matches(',');
            let has_part = msg[has_idx + "has ".len()..].trim().trim_end_matches('.');
            if !needs_part.is_empty() && !has_part.is_empty() {
                return format!("Not enough free disk space: needs {needs_part}, has {has_part}.");
            }
        }
    }
    "Not enough free disk space for this backup and migration. Free up disk space and try again."
        .to_owned()
}

pub fn map_engine_error(err: &EngineError) -> FriendlyError {
    let raw = redact_home(&err.to_string());
    let summary = match err {
        EngineError::UnknownInstance(_) => {
            "The selected Minecraft instance could not be found. Rescan your folders and try again."
                .to_owned()
        }
        EngineError::SameInstance => {
            "Source and destination must be different Minecraft instances.".to_owned()
        }
        EngineError::InvalidPlan => {
            "This plan is out of date or invalid. Create a fresh plan and try again.".to_owned()
        }
        EngineError::UnknownSnapshot(_) => {
            "That backup could not be found. Refresh Backups and try again.".to_owned()
        }
        EngineError::Failed(msg) => map_failed_message(msg),
    };
    FriendlyError {
        summary,
        details: raw,
    }
}

pub fn map_failed_message(msg: &str) -> String {
    let trimmed = msg.trim();
    let lower = trimmed.to_lowercase();

    // Known plain-language UI validation / safety messages are passed through cleanly.
    if is_ui_message(trimmed) {
        return trimmed.to_owned();
    }

    if lower.contains("session lock")
        || lower.contains("game running")
        || lower.contains("instance lock")
        || lower.contains("looks like it's running")
        || lower.contains("minecraft is running")
    {
        return "Minecraft looks like it's running. Close it and try again.".to_owned();
    }
    if lower.contains("insufficient space")
        || lower.contains("not enough space")
        || lower.contains("not enough free disk space")
        || lower.contains("no space left")
    {
        return disk_space_summary(&lower, trimmed);
    }
    if lower.contains("conflict: file changed")
        || lower.contains("changed since execution")
        || lower.contains("destination changed since backup")
        || lower.contains("stale destination")
        || lower.contains("directory changed")
    {
        return "A file was changed after the backup, so it was left alone.".to_owned();
    }
    if lower.contains("cancelled") {
        return "Operation was cancelled. Any files copied so far stay in place and can be undone."
            .to_owned();
    }
    if lower.contains("snapshot has outstanding changes") || lower.contains("snapshot still active")
    {
        return "This backup still protects changes that haven't been undone yet.".to_owned();
    }
    if lower.contains("orphaned delete") {
        return "This update plan has an unmatched mod removal and was stopped safely before making changes."
            .to_owned();
    }
    if lower.contains("missing or damaged backup")
        || lower.contains("verification failed")
        || lower.contains("restoration verification")
        || lower.contains("sha")
        || lower.contains("digest")
    {
        return "File verification failed or a backup file is damaged. Review Backups before continuing."
            .to_owned();
    }
    if lower.contains("permission denied") || lower.contains("access is denied") {
        return "Carryover doesn't have permission to access one of the folders or files. Check permissions and close any apps using them."
            .to_owned();
    }
    if lower.contains("rate limit") || lower.contains("429") {
        return "Modrinth asked Carryover to slow down. Wait a moment and try again.".to_owned();
    }
    if lower.contains("offline")
        || lower.contains("network")
        || lower.contains("dns")
        || lower.contains("timed out")
        || lower.contains("timeout")
        || lower.contains("connection")
    {
        return "Couldn't reach the online service. Check your internet connection and try again."
            .to_owned();
    }
    if lower.contains("modrinth") || lower.contains("mojang") || lower.contains("cdn") {
        return "The mod or version service returned an error. Try again in a moment.".to_owned();
    }
    if lower.contains("configure a new instance parent first") {
        return "Choose an existing folder for new instances in Settings first.".to_owned();
    }
    if lower.contains("planning this category is not implemented") {
        return "One of the selected categories isn't supported yet.".to_owned();
    }
    if lower.contains("in-place mod updates must target") {
        return "Updating mods in place only works for the instance's own Minecraft version."
            .to_owned();
    }
    if lower.contains("multiple destination jars for the same mod id") {
        return "The destination mods folder has multiple older versions of the same mod. Clean up the duplicates first."
            .to_owned();
    }

    "Something went wrong. Open \"Show details\" for technical details.".to_owned()
}

pub fn map_failed_action(failed: &FailedAction, label: &str) -> (String, String) {
    let lower = failed.reason.to_lowercase();
    let summary = match failed.kind {
        FailureKind::UndoConflict => {
            format!("{label} — A file was changed after the backup, so it was left alone.")
        }
        FailureKind::VerificationFailed => {
            format!("{label} — File verification failed after copying or downloading.")
        }
        FailureKind::Failed => {
            if lower.contains("conflict") || lower.contains("changed since") {
                format!("{label} — A file was changed after the backup, so it was left alone.")
            } else if lower.contains("missing or damaged backup")
                || lower.contains("incomplete undo record")
            {
                format!(
                    "{label} — The backup file is missing or damaged, so this file could not be restored."
                )
            } else if lower.contains("insufficient space") || lower.contains("no space left") {
                format!("{label} — Not enough free disk space.")
            } else if lower.contains("permission denied") || lower.contains("access is denied") {
                format!("{label} — Carryover didn't have permission to access this file.")
            } else if lower.contains("session lock") || lower.contains("running") {
                format!("{label} — Minecraft looks like it's running and locked this file.")
            } else {
                format!(
                    "{label} — This step did not finish. Open \"Show details\" below for technical details."
                )
            }
        }
    };
    let details = redact_home(&format!("{label}: {}", failed.reason));
    (summary, details)
}

fn is_ui_message(msg: &str) -> bool {
    matches!(
        msg,
        crate::review::UNSAFE
            | crate::controller::BACKUP_DESTINATION_UNAVAILABLE
            | crate::controller::BACKUP_DESTINATION_CHANGED
            | "Choose at least one category."
            | "Enter a valid instance name and Minecraft version."
            | "Wait for backup removal to finish."
            | "Wait for this run to finish before resetting settings."
            | "First check for updates on Mods to review the Modrinth hash notice."
            | "Choose an existing folder for new instances in Settings."
            | "Choose a source with a confirmed mod loader and Minecraft version."
            | "Operation stopped unexpectedly."
            | "Migration stopped unexpectedly."
            | "Instance inspection stopped unexpectedly."
            | "Loading instances stopped unexpectedly."
            | "Checking for mod updates stopped unexpectedly."
            | "Planning stopped unexpectedly."
            | "Could not save error details."
    ) || msg.starts_with("Selected folder has no 'mods' subfolder")
        || msg.starts_with("This folder has no 'mods' subfolder")
        || msg.starts_with("Choose an existing dedicated directory")
        || msg.starts_with("Choose a different ")
        || msg.starts_with("Enter a ")
        || msg.starts_with("Could not find ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redact_home_replaces_only_home_segments() {
        let home = Path::new("/home/alex");
        assert_eq!(
            redact_home_with("failed at /home/alex/.minecraft/saves", Some(home)),
            "failed at ~/.minecraft/saves"
        );
        assert_eq!(
            redact_home_with("other /home/alexander/mods unchanged", Some(home)),
            "other /home/alexander/mods unchanged"
        );
        let win_home = Path::new(r"C:\Users\Alice");
        assert_eq!(
            redact_home_with(
                r"failed at C:\Users\Alice\AppData\.minecraft",
                Some(win_home)
            ),
            r"failed at ~\AppData\.minecraft"
        );
        assert_eq!(
            redact_home_with("failed at C:/Users/Alice/.minecraft", Some(win_home)),
            "failed at ~/.minecraft"
        );
    }

    #[test]
    fn engine_errors_and_report_failures_map_to_plain_language_with_redacted_details() {
        let home = Path::new("/home/alex");
        let running = map_engine_error(&EngineError::Failed(
            "session lock unavailable: /home/alex/.minecraft/saves/World/session.lock".into(),
        ));
        assert!(running
            .summary
            .contains("Minecraft looks like it's running"));
        assert!(!running.summary.contains("session lock unavailable"));

        let space = map_engine_error(&EngineError::Failed(
            "Not enough free disk space: needs 120 MB, has 45 MB".into(),
        ));
        assert_eq!(
            space.summary,
            "Not enough free disk space: needs 120 MB, has 45 MB."
        );

        let unknown = map_engine_error(&EngineError::Failed(
            "unexpected internal error at /home/alex/mods".into(),
        ));
        assert!(unknown.summary.contains("Show details"));
        assert!(!unknown.summary.contains("unexpected internal error"));
        assert_eq!(
            redact_home_with(&unknown.details, Some(home)),
            "operation failed: unexpected internal error at ~/mods"
        );

        let (conflict_summary, conflict_details) = map_failed_action(
            &FailedAction {
                kind: FailureKind::UndoConflict,
                action_id: "a".into(),
                reason: "conflict: file changed since execution".into(),
            },
            "options.txt",
        );
        assert_eq!(
            conflict_summary,
            "options.txt — A file was changed after the backup, so it was left alone."
        );
        assert!(conflict_details.contains("conflict: file changed since execution"));
    }
}
