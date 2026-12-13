use crate::{review, run::Run, ReportView};
use carryover_types::Report;
use std::path::Path;

fn basename(path: &Path) -> String {
    review::path(path.file_name().map(Path::new).unwrap_or(path))
}

pub fn build(run: &Run, report: Option<&Report>, message: &str) -> ReportView {
    let mut raw_details = Vec::new();
    if let Some(outcome_details) = &run.outcome_details {
        if !outcome_details.is_empty() {
            raw_details.push(outcome_details.clone());
        }
    }
    let mut view = ReportView {
        duplicate: run.mod_update
            && (run.cancelled || report.is_some_and(|r| !r.failed.is_empty())),
        undo: run.undo,
        destination_path: run.destination_path.clone().into(),
        outcome: message.into(),
        ..Default::default()
    };
    let Some(report) = report else {
        view.details = raw_details.join("\n").into();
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
        let (friendly_line, raw_line) = crate::errors::map_failed_action(f, &label(&f.action_id));
        raw_details.push(raw_line);
        if run.undo && f.kind == carryover_types::FailureKind::UndoConflict {
            conflicts.push(friendly_line);
        } else {
            failures.push(friendly_line);
        }
    }
    view.failures = failures.join("\n").into();
    view.conflicts = conflicts.join("\n").into();
    view.details = raw_details.join("\n").into();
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
                    kind: carryover_types::FailureKind::UndoConflict,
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
        let view = build(&Run::restore("backup", String::new()), Some(&report), "");
        assert!(view.conflicts.contains("changed after the backup"));
        assert!(!view.conflicts.contains("conflict: file changed"));
        assert!(!view.failures.contains("changed after the backup"));
        assert!(view.failures.contains("missing or damaged"));
        assert!(view
            .details
            .contains("conflict: file changed since execution"));
        assert!(view.details.contains("missing or damaged backup"));
        assert_eq!((view.completed, view.failed), (1, 2));
    }
}
