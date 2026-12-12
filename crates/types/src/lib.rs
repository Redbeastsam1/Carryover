//! Shared in-memory contract. IDs are opaque and stable within their scope.
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use thiserror::Error;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Copy)]
#[serde(rename_all = "snake_case")]
pub enum Loader {
    Vanilla,
    Fabric,
    Quilt,
    Forge,
    NeoForge,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Copy)]
#[serde(rename_all = "snake_case")]
pub enum Launcher {
    Prism,
    Vanilla,
    Folder,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McVersion {
    pub release: String,
    pub data_version: Option<i32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Instance {
    pub id: String,
    pub name: String,
    pub root: PathBuf,
    pub launcher: Launcher,
    pub loader: Loader,
    pub version: McVersion,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UpdateStatus {
    Current,
    Available { version: String },
    Incompatible,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModInfo {
    pub id: String,
    pub name: String,
    pub installed: String,
    pub status: UpdateStatus,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Copy)]
#[serde(rename_all = "snake_case")]
pub enum Category {
    Worlds,
    Servers,
    Options,
    ModConfigs,
    ResourcePacks,
    ShaderPacks,
    Xaero,
    Litematica,
    Schematics,
    Screenshots,
    Mods,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Copy)]
#[serde(rename_all = "snake_case")]
pub enum ActionKind {
    Copy,
    Overwrite,
    /// Copy using a new destination name. Preserve the source.
    Rename,
    Skip,
    Create,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Action {
    pub id: String,
    pub kind: ActionKind,
    pub source: PathBuf,
    pub destination: PathBuf,
    pub category: Category,
    pub size_bytes: u64,
    /// The only user-editable field. Skip actions must stay unselected.
    pub selected: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Warning {
    Downgrade { from: McVersion, to: McVersion },
    DestinationExists { action_id: String },
    ReviewCompatibility { category: Category },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
/// Source and destination refer to Instance IDs, never raw paths.
pub struct PlanRequest {
    pub from: String,
    pub to: String,
    pub include: Vec<Category>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
/// Dry-run result. Preserve action order and warnings during review.
pub struct Plan {
    pub request: PlanRequest,
    pub actions: Vec<Action>,
    pub warnings: Vec<Warning>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EngineCommand {
    Instances,
    Mods { instance: String },
    Plan(PlanRequest),
    Execute(Plan),
    Undo { snapshot_id: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Copy)]
#[serde(rename_all = "snake_case")]
pub enum ProgressUnit {
    Bytes,
    Items,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Copy)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    Backup,
    Execute,
    Verify,
    Undo,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Report {
    pub snapshot_id: Option<String>,
    pub completed: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
/// One command per stream. Completed and Error are mutually exclusive terminals.
pub enum Event {
    Instances(Vec<Instance>),
    Mods(Vec<ModInfo>),
    PlanReady(Plan),
    Warning(Warning),
    Stage(Stage),
    Progress {
        action_id: String,
        done: u64,
        total: u64,
        unit: ProgressUnit,
    },
    Report(Report),
    Completed,
    Error(EngineError),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Error)]
#[serde(rename_all = "snake_case")]
pub enum EngineError {
    #[error("unknown instance: {0}")]
    UnknownInstance(String),
    #[error("source and destination must differ")]
    SameInstance,
    #[error("invalid or stale plan")]
    InvalidPlan,
    #[error("unknown snapshot: {0}")]
    UnknownSnapshot(String),
    #[error("operation failed: {0}")]
    Failed(String),
}

#[cfg(test)]
mod tests {
    use super::*;
    fn round_trip<T: Serialize + serde::de::DeserializeOwned + std::fmt::Debug + PartialEq>(
        value: T,
    ) {
        assert_eq!(
            serde_json::from_slice::<T>(&serde_json::to_vec(&value).unwrap()).unwrap(),
            value
        );
    }
    #[test]
    fn wire_format() {
        let plan = Plan {
            request: PlanRequest {
                from: "a".into(),
                to: "b".into(),
                include: vec![Category::Worlds],
            },
            actions: vec![Action {
                id: "world".into(),
                kind: ActionKind::Copy,
                source: r"C:\游戏\🌍".into(),
                destination: r"\\server\保存\🌍".into(),
                category: Category::Worlds,
                size_bytes: 100,
                selected: false,
            }],
            warnings: vec![Warning::ReviewCompatibility {
                category: Category::Worlds,
            }],
        };
        round_trip(Event::PlanReady(plan.clone()));
        round_trip(EngineCommand::Execute(plan));
        round_trip(Event::Error(EngineError::SameInstance));
        round_trip(Event::Progress {
            action_id: "world".into(),
            done: 10,
            total: 100,
            unit: ProgressUnit::Bytes,
        });
    }
}
