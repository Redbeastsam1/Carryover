use crate::{review, run::Run, ReportView};
use carryover_types::Report;
use std::path::Path;

fn basename(path: &Path) -> String {
    review::path(path.file_name().map(Path::new).unwrap_or(path))
}

// v0.4 embeds the undo conflict in the failure reason, after the affected path.
fn modified(reason: &str) -> bool {
    let lower = reason.to_ascii_lowercase();
    lower.contains("conflict: file changed since execution")
        || lower.ends_with("directory changed")
        || lower.contains("modified since")
        || lower.contains("changed since the run")
}

pub fn build(run: &Run, report: Option<&Report>, message: &str) -> ReportView {
    let mut view = ReportView {
        undo: run.undo,
        outcome: message.into(),
        ..Default::default()
    };
    let Some(report) = report else {
        return view;
    };
    view.received = true;
    view.snapshot = report.snapshot_id.clone().unwrap_or_default().into();
    view.completed = report.completed.len() as i32;
    view.failed = report.failed.len() as i32;
    let label = |id: &String| run.labels.get(id).unwrap_or(id).clone();
    view.completed_list = report
        .completed
        .iter()
        .map(label)
        .collect::<Vec<_>>()
        .join("\n")
        .into();
    let mut conflicts = Vec::new();
    let mut failures = Vec::new();
    for f in &report.failed {
        let line = format!("{} — {}", label(&f.action_id), f.reason);
        if run.undo && modified(&f.reason) {
            conflicts.push(line);
        } else {
            failures.push(line);
        }
    }
    view.failures = failures.join("\n").into();
    view.conflicts = conflicts.join("\n").into();
    if !run.undo {
        let mut renamed = Vec::new();
        for (id, dest) in &report.resolved_destinations {
            if let Some(original) = run.originals.get(id) {
                if original.file_name() != dest.file_name() {
                    renamed.push(format!(
                        "{} saved as {}",
                        basename(original),
                        basename(dest)
                    ));
                }
            }
        }
        view.renamed = renamed.join("\n").into();
    }
    view
}

#[cfg(test)]
mod tests {
    use super::*;
    use carryover_types::FailedAction;

    #[test]
    fn resolved_names_and_undo_conflicts_are_separate() {
        let mut run = Run::default();
        run.originals.insert("a".into(), "docs/report.txt".into());
        let report = Report {
            completed: vec!["a".into()],
            failed: vec![
                FailedAction {
                    kind: Default::default(),
                    action_id: "b".into(),
                    reason: "options.txt: conflict: file changed since execution".into(),
                },
                FailedAction {
                    kind: Default::default(),
                    action_id: "c".into(),
                    reason: "missing or damaged backup".into(),
                },
            ],
            resolved_destinations: [("a".into(), "docs/report (2).txt".into())].into(),
            snapshot_id: Some("backup".into()),
        };
        let view = build(&run, Some(&report), "");
        assert_eq!(view.renamed, "report.txt saved as report (2).txt");
        assert!(view.conflicts.is_empty());
        let view = build(&Run::restore("backup"), Some(&report), "");
        assert!(view.conflicts.contains("options.txt"));
        assert!(!view.failures.contains("options.txt"));
        assert!(view.failures.contains("damaged backup"));
        assert_eq!((view.completed, view.failed), (1, 2));
    }
}
