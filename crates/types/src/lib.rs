//! Shared in-memory contract. IDs are opaque and stable within their scope.
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::PathBuf};

pub type InstanceId = String;
use thiserror::Error;

#[derive(Debug, Clone, Hash, PartialEq, Eq, Serialize, Deserialize, Copy)]
#[serde(rename_all = "snake_case")]
pub enum Loader {
    Unknown,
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

#[derive(Debug, Clone, Copy, Default, Hash, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VersionKind {
    #[default]
    Release,
    Snapshot,
}

#[derive(Debug, Clone, Hash, PartialEq, Eq, Serialize, Deserialize)]
pub struct McVersion {
    pub release: String,
    pub data_version: Option<i32>,
}

#[derive(Debug, Clone, Hash, PartialEq, Eq, Serialize, Deserialize)]
pub struct MinecraftVersionInfo {
    pub version: McVersion,
    #[serde(default)]
    pub kind: VersionKind,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DetectedCategory {
    pub category: Category,
    pub entries: u64,
    pub files: u64,
    pub bytes: u64,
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
    /// Download metadata for the target build's primary file.
    Available {
        version: String,
        version_id: String,
        file_name: String,
        url: String,
        sha512: String,
    },
    Unreadable {
        reason: String,
    },
    NoBuildForTarget {
        alternatives: Vec<Alternative>,
    },
    Incompatible,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Alternative {
    pub project_id: String,
    pub title: String,
    pub url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModInfo {
    /// Local archive name, distinct from the target build's file name.
    pub file_name: String,
    pub project_id: Option<String>,
    pub installed_version_id: Option<String>,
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
    MissingDependency {
        mod_name: String,
        dependency: String,
    },
    SymlinkSkipped {
        action_id: String,
        relative_path: PathBuf,
    },
    GameRunning,
    Downgrade {
        from: McVersion,
        to: McVersion,
    },
    DestinationExists {
        action_id: String,
    },
    ReviewCompatibility {
        category: Category,
        #[serde(default)]
        entry: Option<String>,
    },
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
pub struct ModSelection {
    pub file_name: String,
    pub project_id: String,
}

#[derive(Debug, Clone, Copy, Default, Hash, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReleaseChannel {
    #[default]
    Release,
    Beta,
    Alpha,
}

#[derive(Debug, Clone, Copy, Default, Hash, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UpdateKind {
    #[default]
    Mod,
    ResourcePack,
    ShaderPack,
}

#[derive(Debug, Clone, Copy, Default, Hash, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AnalysisDestination {
    #[default]
    Client,
    Server,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateResult {
    pub kind: UpdateKind,
    pub entries: Vec<ModInfo>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnalysisResult {
    pub instance: InstanceId,
    pub destination: AnalysisDestination,
    pub issues: Vec<AnalysisIssue>,
    pub unreadable: Vec<UnreadableArchive>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnreadableArchive {
    pub file_name: String,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AnalysisIssue {
    DuplicateModId {
        mod_id: String,
        file_names: Vec<String>,
    },
    ClientOnly {
        mod_id: String,
        file_name: String,
    },
    MissingRequiredDependency {
        mod_id: String,
        file_name: String,
        dependency_id: String,
        #[serde(default)]
        required_version: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfigDiffResult {
    pub from: InstanceId,
    pub to: InstanceId,
    pub entries: Vec<ConfigDiffEntry>,
    #[serde(default)]
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfigDiffEntry {
    pub path: PathBuf,
    pub change: ConfigChange,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConfigChange {
    OnlyFrom,
    OnlyTo,
    Text {
        unified_diff: String,
        #[serde(default)]
        truncated: bool,
    },
    Differs,
    Skipped {
        reason: ConfigSkipReason,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConfigSkipReason {
    TooLarge,
    Unreadable,
    Symlink,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiagnosticsResult {
    pub text: String,
}

#[derive(Debug, Clone, Hash, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanRequest {
    #[serde(default)]
    pub release_channel: ReleaseChannel,
    /// Applies only to Category::Mods. None means all, Some([]) means none.
    #[serde(default)]
    pub mod_selection: Option<Vec<ModSelection>>,
    /// Applies only to Category::Xaero. Maps `Multiplayer_<old>` folder keys to `Multiplayer_<new>`.
    #[serde(default)]
    pub server_remap: BTreeMap<String, String>,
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
    #[serde(default)]
    pub destination_root: Option<PathBuf>,
    #[serde(default)]
    pub created_new_instance: bool,
    pub created_at_unix_secs: u64,
    pub completed_count: u64,
    pub failed_count: u64,
    pub backup_bytes: u64,
    pub written_bytes: u64,
    pub can_undo: bool,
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
    ListMinecraftVersions,
    Detect {
        instance: InstanceId,
    },
    Mods {
        instance: InstanceId,
    },
    CheckModUpdates {
        instance: InstanceId,
        target_version: McVersion,
        #[serde(default)]
        release_channel: ReleaseChannel,
        #[serde(default)]
        kind: UpdateKind,
    },
    Analyze {
        instance: InstanceId,
        #[serde(default)]
        destination: AnalysisDestination,
    },
    ConfigDiff {
        from: InstanceId,
        to: InstanceId,
    },
    Diagnostics,
    ListSnapshots,
    Cancel {
        operation_id: String,
    },
    DeleteSnapshot {
        snapshot_id: String,
        #[serde(default)]
        force: bool,
    },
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
#[serde(rename_all = "snake_case")]
#[derive(Default)]
pub enum FailureKind {
    #[default]
    Failed,
    VerificationFailed,
    UndoConflict,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FailedAction {
    #[serde(default)]
    pub kind: FailureKind,
    pub action_id: String,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Report {
    /// Action ID to the actual destination relative to the game root.
    #[serde(default)]
    pub resolved_destinations: BTreeMap<String, PathBuf>,
    pub failed: Vec<FailedAction>,
    pub snapshot_id: Option<String>,
    pub completed: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
/// One command per stream. Completed and Error are mutually exclusive terminals.
pub enum Event {
    Started {
        operation_id: String,
        total_actions: u64,
        total_bytes: u64,
    },
    Instances(Vec<Instance>),
    MinecraftVersions(Vec<MinecraftVersionInfo>),
    Detected(Vec<DetectedCategory>),
    Mods(Vec<ModInfo>),
    Updates(UpdateResult),
    Analysis(AnalysisResult),
    ConfigDiff(ConfigDiffResult),
    Diagnostics(DiagnosticsResult),
    Snapshots(Vec<SnapshotInfo>),
    Settings(Settings),
    PlanReady(Plan),
    Warning(Warning),
    Stage(Stage),
    Progress {
        #[serde(default)]
        bytes_done: u64,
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
                release_channel: ReleaseChannel::default(),
                mod_selection: None,
                server_remap: BTreeMap::new(),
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
                entry: None,
            }],
        };
        round_trip(Event::PlanReady(plan.clone()));
        round_trip(EngineCommand::Execute {
            plan,
            continue_on_error: false,
        });
        round_trip(Event::Error(EngineError::SameInstance));
        round_trip(Event::Progress {
            bytes_done: 10,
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
            release_channel: ReleaseChannel::default(),
            mod_selection: Some(vec![ModSelection {
                file_name: "地図.jar".into(),
                project_id: "maps".into(),
            }]),
            server_remap: BTreeMap::new(),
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
            release_channel: ReleaseChannel::Beta,
            kind: UpdateKind::ShaderPack,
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
            resolved_destinations: BTreeMap::from([("a".into(), "保存/test".into())]),
            snapshot_id: None,
            completed: vec![],
            failed: vec![FailedAction {
                kind: FailureKind::VerificationFailed,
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

    #[test]
    fn mod_update_wire_format() {
        round_trip(Loader::Unknown);
        round_trip(Event::Mods(vec![ModInfo {
            id: "maps".into(),
            name: "Maps".into(),
            installed: "1.0".into(),
            file_name: "地図.jar".into(),
            project_id: Some("abc".into()),
            installed_version_id: Some("old".into()),
            status: UpdateStatus::Available {
                version: "2.0".into(),
                version_id: "new".into(),
                file_name: "map-2.jar".into(),
                url: "https://example.invalid/map-2.jar".into(),
                sha512: "a".repeat(128),
            },
        }]));
        round_trip(UpdateStatus::Unreadable {
            reason: "invalid archive".into(),
        });
        round_trip(UpdateStatus::NoBuildForTarget {
            alternatives: vec![Alternative {
                project_id: "other".into(),
                title: "Other maps".into(),
                url: Some("https://example.invalid".into()),
            }],
        });
        let mut request: PlanRequest = serde_json::from_str(
            r#"{"from":"a","to":{"existing":"b"},"conflict_policy":"skip","include":["mods"]}"#,
        )
        .unwrap();
        assert_eq!(request.mod_selection, None);
        request.mod_selection = Some(vec![]);
        round_trip(request);
    }

    #[test]
    fn snapshot_events_and_legacy_reports() {
        round_trip(Event::Snapshots(vec![SnapshotInfo {
            destination_root: None,
            created_new_instance: false,
            id: "run".into(),
            name: "Backup".into(),
            created_at_unix_secs: 42,
            completed_count: 3,
            failed_count: 1,
            backup_bytes: 1024,
            written_bytes: 2048,
            can_undo: true,
        }]));
        round_trip(Event::Warning(Warning::SymlinkSkipped {
            action_id: "world".into(),
            relative_path: "saves/世界/link".into(),
        }));
        let old: Report =
            serde_json::from_str(r#"{"completed":["a"],"failed":[],"snapshot_id":"old"}"#).unwrap();
        assert_eq!(old.completed, ["a"]);
        assert!(old.resolved_destinations.is_empty());
        round_trip(old);
    }

    #[test]
    fn v05_compatibility() {
        let f: FailedAction = serde_json::from_str(r#"{"action_id":"a","reason":"disk"}"#).unwrap();
        assert_eq!(f.kind, FailureKind::Failed);
        round_trip(f);
        let e: Event = serde_json::from_str(
            r#"{"progress":{"action_id":"a","unit":"bytes","done":1,"total":2}}"#,
        )
        .unwrap();
        assert!(matches!(e, Event::Progress { bytes_done: 0, .. }));
        round_trip(e);
        let d: EngineCommand =
            serde_json::from_str(r#"{"delete_snapshot":{"snapshot_id":"s"}}"#).unwrap();
        assert!(matches!(
            d,
            EngineCommand::DeleteSnapshot { force: false, .. }
        ));
        round_trip(d);
        round_trip(Event::Started {
            operation_id: "o".into(),
            total_bytes: 7,
            total_actions: 1,
        });
        round_trip(EngineCommand::Cancel {
            operation_id: "o".into(),
        });
        round_trip(Warning::MissingDependency {
            mod_name: "m".into(),
            dependency: "p".into(),
        });
        round_trip(FailureKind::UndoConflict);
    }

    #[test]
    fn v06_compatibility() {
        let old_warning: Event =
            serde_json::from_str(r#"{"warning":{"review_compatibility":{"category":"worlds"}}}"#)
                .unwrap();
        assert_eq!(
            old_warning,
            Event::Warning(Warning::ReviewCompatibility {
                category: Category::Worlds,
                entry: None,
            })
        );
        round_trip(old_warning);
        round_trip(Event::Warning(Warning::ReviewCompatibility {
            category: Category::ModConfigs,
            entry: Some("sodium-options.json".into()),
        }));
        round_trip(EngineCommand::ListMinecraftVersions);
        round_trip(Event::MinecraftVersions(vec![
            MinecraftVersionInfo {
                version: McVersion {
                    release: "26.4".into(),
                    data_version: Some(5136),
                },
                kind: VersionKind::Release,
            },
            MinecraftVersionInfo {
                version: McVersion {
                    release: "26.4.1-rc-1".into(),
                    data_version: None,
                },
                kind: VersionKind::Snapshot,
            },
        ]));
        let default_kind: MinecraftVersionInfo =
            serde_json::from_str(r#"{"version":{"release":"1.21.4","data_version":4189}}"#)
                .unwrap();
        assert_eq!(default_kind.kind, VersionKind::Release);
        round_trip(EngineCommand::Detect {
            instance: "prism".into(),
        });
        round_trip(Event::Detected(vec![DetectedCategory {
            category: Category::Worlds,
            entries: 2,
            files: 14,
            bytes: 4096,
        }]));
    }

    #[test]
    fn v07_compatibility() {
        let v06_request: PlanRequest = serde_json::from_str(
            r#"{"from":"a","to":{"existing":"b"},"target_version":null,"conflict_policy":"overwrite","include":["xaero"]}"#,
        )
        .unwrap();
        assert!(v06_request.server_remap.is_empty());
        assert_eq!(v06_request.mod_selection, None);
        round_trip(v06_request);

        let with_remap = EngineCommand::Plan(PlanRequest {
            release_channel: ReleaseChannel::default(),
            mod_selection: None,
            server_remap: BTreeMap::from([(
                "Multiplayer_old.example.com_25565".into(),
                "Multiplayer_new.example.com_25565".into(),
            )]),
            from: "prism".into(),
            to: Destination::Existing("vanilla".into()),
            target_version: None,
            conflict_policy: ConflictPolicy::KeepBoth,
            include: vec![Category::Xaero],
        });
        round_trip(with_remap);
    }
    #[test]
    fn v08_wire_compatibility() {
        let old: EngineCommand = serde_json::from_str(r#"{"check_mod_updates":{"instance":"a","target_version":{"release":"1.21","data_version":null}}}"#).unwrap();
        assert!(matches!(
            old,
            EngineCommand::CheckModUpdates {
                release_channel: ReleaseChannel::Release,
                kind: UpdateKind::Mod,
                ..
            }
        ));
        let old_snapshot: SnapshotInfo = serde_json::from_str(r#"{"id":"old","name":"old","created_at_unix_secs":0,"completed_count":0,"failed_count":0,"backup_bytes":0,"written_bytes":0,"can_undo":false}"#).unwrap();
        assert_eq!(old_snapshot.destination_root, None);
        assert!(!old_snapshot.created_new_instance);
        round_trip(EngineCommand::Analyze {
            instance: "a".into(),
            destination: AnalysisDestination::Server,
        });
        round_trip(Event::Analysis(AnalysisResult {
            instance: "a".into(),
            destination: AnalysisDestination::Server,
            issues: vec![AnalysisIssue::ClientOnly {
                mod_id: "map".into(),
                file_name: "map.jar".into(),
            }],
            unreadable: vec![],
        }));
        round_trip(EngineCommand::ConfigDiff {
            from: "a".into(),
            to: "b".into(),
        });
        round_trip(Event::ConfigDiff(ConfigDiffResult {
            from: "a".into(),
            to: "b".into(),
            entries: vec![ConfigDiffEntry {
                path: "example".into(),
                change: ConfigChange::Differs,
            }],
            truncated: false,
        }));
        round_trip(EngineCommand::Diagnostics);
        round_trip(Event::Diagnostics(DiagnosticsResult {
            text: "Carryover".into(),
        }));
        round_trip(Event::Updates(UpdateResult {
            kind: UpdateKind::ResourcePack,
            entries: vec![],
        }));
    }
}
