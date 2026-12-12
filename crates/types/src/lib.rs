//! Shared in-memory contract. IDs are opaque and stable within their scope.
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

pub type InstanceId = String;
use thiserror::Error;

#[derive(Debug, Clone, Hash, PartialEq, Eq, Serialize, Deserialize, Copy)]
#[serde(rename_all = "snake_case")]
pub enum Loader {
    Vanilla,
    Fabric,
    Quilt,
    Forge,
    NeoForge,
}

#[derive(Debug, Clone, Hash, PartialEq, Eq, Serialize, Deserialize, Copy)]
#[serde(rename_all = "snake_case")]
pub enum Launcher {
    Prism,
    Vanilla,
    Folder,
}

#[derive(Debug, Clone, Hash, PartialEq, Eq, Serialize, Deserialize)]
pub struct McVersion {
    pub release: String,
    pub data_version: Option<i32>,
}

#[derive(Debug, Clone, Hash, PartialEq, Eq, Serialize, Deserialize)]
pub struct Instance {
    pub id: InstanceId,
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
    NoBuildForTarget { alternatives: Vec<String> },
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

#[derive(Debug, Clone, Hash, PartialEq, Eq, Serialize, Deserialize, Copy)]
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

#[derive(Debug, Clone, Hash, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActionKind {
    Copy,
    Overwrite,
    /// Copy using a new destination name. Preserve the source.
    CopyAs,
    Download {
        project_id: String,
        version_id: String,
        sha: String,
        url: String,
    },
    /// Destination only. Never delete a source file.
    Delete,
    WriteFile {
        content: Vec<u8>,
    },
    Skip,
    Create,
}

#[derive(Debug, Clone, Hash, PartialEq, Eq, Serialize, Deserialize)]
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

#[derive(Debug, Clone, Hash, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Warning {
    GameRunning,
    Downgrade { from: McVersion, to: McVersion },
    DestinationExists { action_id: String },
    ReviewCompatibility { category: Category },
}

#[derive(Debug, Clone, Hash, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Destination {
    Existing(InstanceId),
    NewInstance {
        name: String,
        version: McVersion,
        loader: Loader,
        launcher: Launcher,
    },
}

#[derive(Debug, Clone, Copy, Hash, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConflictPolicy {
    Overwrite,
    Skip,
    KeepBoth,
}

#[derive(Debug, Clone, Hash, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanRequest {
    pub from: InstanceId,
    pub to: Destination,
    pub target_version: Option<McVersion>,
    pub conflict_policy: ConflictPolicy,
    pub include: Vec<Category>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
/// Dry-run result. Preserve action order and warnings during review.
pub struct Plan {
    /// Engine-issued revision of the immutable preview. Selection is excluded.
    pub fingerprint: String,
    pub request: PlanRequest,
    pub actions: Vec<Action>,
    pub warnings: Vec<Warning>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapshotInfo {
    pub id: String,
    pub name: String,
}

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub modrinth_api_key: Option<String>,
    pub curseforge_api_key: Option<String>,
    pub default_source: Option<PathBuf>,
    pub default_destination: Option<PathBuf>,
    pub backup_dir: Option<PathBuf>,
}

impl std::fmt::Debug for Settings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Settings")
            .field("default_source", &self.default_source)
            .field("default_destination", &self.default_destination)
            .field("backup_dir", &self.backup_dir)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EngineCommand {
    Instances,
    Mods {
        instance: InstanceId,
    },
    CheckModUpdates {
        instance: InstanceId,
        target_version: McVersion,
    },
    ListSnapshots,
    GetSettings,
    SetSettings(Settings),
    Plan(PlanRequest),
    Execute {
        plan: Plan,
        continue_on_error: bool,
    },
    Undo {
        snapshot_id: String,
    },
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
pub struct FailedAction {
    pub action_id: String,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Report {
    pub failed: Vec<FailedAction>,
    pub snapshot_id: Option<String>,
    pub completed: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
/// One command per stream. Completed and Error are mutually exclusive terminals.
pub enum Event {
    Instances(Vec<Instance>),
    Mods(Vec<ModInfo>),
    Snapshots(Vec<SnapshotInfo>),
    Settings(Settings),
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
            fingerprint: "fixture".into(),
            request: PlanRequest {
                from: "a".into(),
                to: Destination::Existing("b".into()),
                target_version: None,
                conflict_policy: ConflictPolicy::Overwrite,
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
        round_trip(EngineCommand::Execute {
            plan,
            continue_on_error: false,
        });
        round_trip(Event::Error(EngineError::SameInstance));
        round_trip(Event::Progress {
            action_id: "world".into(),
            done: 10,
            total: 100,
            unit: ProgressUnit::Bytes,
        });
    }

    #[test]
    fn revision_wire_format() {
        let version = McVersion {
            release: "1.21".into(),
            data_version: Some(3953),
        };
        round_trip(EngineCommand::Plan(PlanRequest {
            from: "prism".into(),
            to: Destination::NewInstance {
                name: "建築".into(),
                version: version.clone(),
                loader: Loader::Fabric,
                launcher: Launcher::Prism,
            },
            target_version: Some(version.clone()),
            include: vec![Category::Mods],
            conflict_policy: ConflictPolicy::KeepBoth,
        }));
        round_trip(EngineCommand::CheckModUpdates {
            instance: "prism".into(),
            target_version: version,
        });
        round_trip(ActionKind::WriteFile {
            content: vec![0, 255],
        });
        round_trip(ActionKind::Download {
            project_id: "a".into(),
            version_id: "b".into(),
            sha: "c".into(),
            url: "https://example.invalid".into(),
        });
        round_trip(ActionKind::Delete);
        round_trip(ActionKind::CopyAs);
        round_trip(Event::Warning(Warning::GameRunning));
        round_trip(Event::Report(Report {
            snapshot_id: None,
            completed: vec![],
            failed: vec![FailedAction {
                action_id: "a".into(),
                reason: "fixture".into(),
            }],
        }));
        let cmd = EngineCommand::SetSettings(Settings {
            modrinth_api_key: Some("secret".into()),
            ..Settings::default()
        });
        assert!(!format!("{cmd:?}").contains("secret"));
        round_trip(cmd);
    }
}
