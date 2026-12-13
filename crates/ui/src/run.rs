use crate::{review, RunView};
use carryover_types::{Event, Plan, ProgressUnit, Stage};
use std::collections::{HashMap, VecDeque};

#[derive(Default)]
pub struct Run {
    pub labels: HashMap<String, String>,
    pub destination_path: String,
    pub outcome_details: Option<String>,
    pub operation: Option<String>,
    total_bytes: u64,
    total_actions: u64,
    pub mod_update: bool,
    pub game_running: bool,
    pub cancelled: bool,
    pub undo: bool,
    pub originals: HashMap<String, std::path::PathBuf>,
    fractions: HashMap<String, f64>,
    entries: VecDeque<String>,
    view: RunView,
}

impl Run {
    pub fn migration(plan: &Plan, destination_path: String) -> Self {
        let mut run = Self {
            mod_update: review::inplace(plan),
            destination_path,
            ..Default::default()
        };
        for action in plan.actions.iter().filter(|a| a.selected) {
            let p = if action.source.as_os_str().is_empty() {
                &action.destination
            } else {
                &action.source
            };
            run.originals.insert(action.id.clone(), p.clone());
            run.labels.insert(action.id.clone(), review::path(p));
            run.fractions.insert(action.id.clone(), 0.);
        }
        run.view.stage = "Backup".into();
        run.view.current = "Preparing the migration".into();
        run.log(format!(
            "Migration requested · {} actions",
            run.labels.len()
        ));
        run
    }

    pub fn restore(snapshot: &str, destination_path: String) -> Self {
        let mut run = Self {
            undo: true,
            destination_path,
            ..Default::default()
        };
        run.view.stage = "Undo".into();
        run.view.undo = true;
        run.view.current = "Checking destination files".into();
        run.log(format!("Undo requested · {snapshot}"));
        run
    }

    fn log(&mut self, entry: String) {
        self.entries.push_front(entry);
        self.entries.truncate(150);
    }

    pub fn view(&self) -> RunView {
        RunView {
            cancelling: self.cancelled,
            log: self
                .entries
                .iter()
                .map(String::as_str)
                .collect::<Vec<_>>()
                .join("\n")
                .into(),
            ..self.view.clone()
        }
    }

    pub fn event(&mut self, event: &Event) -> bool {
        match event {
            Event::Started {
                operation_id,
                total_bytes,
                total_actions,
            } => {
                self.operation = Some(operation_id.clone());
                self.total_bytes = *total_bytes;
                self.total_actions = *total_actions;
                self.log(format!(
                    "{} actions · {}",
                    total_actions,
                    review::size((*total_bytes).into())
                ));
            }
            Event::Stage(stage) => {
                let (name, description) = match stage {
                    Stage::Backup => ("Backup", "Backing up destination files"),
                    Stage::Execute => ("Execute", "Applying selected actions"),
                    Stage::Verify => ("Verify", "Checking the results"),
                    Stage::Undo => ("Undo", "Restoring the snapshot"),
                };
                self.view.stage = name.into();
                self.view.current = description.into();
                self.view.detail = Default::default();
                self.log(description.into());
            }
            Event::Progress {
                action_id,
                done,
                total,
                unit,
                bytes_done,
            } => {
                let label = self.labels.get(action_id).unwrap_or(action_id);
                let detail = match unit {
                    ProgressUnit::Bytes => format!(
                        "{} of {}",
                        review::size((*done).into()),
                        review::size((*total).into())
                    ),
                    ProgressUnit::Items => format!("{done} of {total} items"),
                };
                // Units describe the same action. Count each action once even when both arrive.
                let value = self.fractions.entry(action_id.clone()).or_default();
                if *total != 0 {
                    *value = value.max((*done as f64 / *total as f64).min(1.));
                }
                self.view.percent = if self.total_bytes > 0 {
                    (u128::from(*bytes_done) * 100 / u128::from(self.total_bytes)).min(100) as i32
                } else {
                    (100. * self.fractions.values().sum::<f64>()
                        / self.total_actions.max(self.fractions.len() as u64) as f64)
                        .floor() as i32
                };
                let changed = self.view.current != label.as_str();
                self.view.current = label.as_str().into();
                self.view.detail = detail.clone().into();
                if changed || done == total {
                    self.log(format!("{label} · {detail}"));
                }
            }
            _ => return false,
        }
        true
    }

    pub fn finish(&mut self, message: &str) {
        self.log(message.into());
        self.view.current = message.into();
        self.view.detail = Default::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mixed_units_do_not_double_count_an_action() {
        let mut run = Run::default();
        run.fractions.extend([("a".into(), 0.), ("b".into(), 0.)]);
        for (action, done, unit, expected) in [
            ("a", 1, ProgressUnit::Bytes, 25),
            ("a", 2, ProgressUnit::Items, 50),
            ("a", 2, ProgressUnit::Bytes, 50),
            ("b", 1, ProgressUnit::Items, 75),
        ] {
            run.event(&Event::Progress {
                bytes_done: 0,
                action_id: action.into(),
                done,
                total: 2,
                unit,
            });
            assert_eq!(run.view().percent, expected);
        }
    }
}
