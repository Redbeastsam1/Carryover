use crate::{Engine, Operation, Operations};
use carryover_types::*;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::{Arc, Mutex};
use tokio::sync::mpsc::{self, Receiver, Sender};

#[derive(Default, Clone)]
pub struct MockEngine {
    ops: Operations,
    snapshot: Arc<std::sync::atomic::AtomicU8>,
    settings: Arc<Mutex<Settings>>,
    failure: Option<String>,
}

impl MockEngine {
    /// Simulate a failure without modifying a reviewed action.
    pub fn failing_action(id: impl Into<String>) -> Self {
        Self {
            failure: Some(id.into()),
            ..Self::default()
        }
    }
}

impl Engine for MockEngine {
    fn submit(&self, command: EngineCommand) -> Receiver<Event> {
        let (tx, rx) = mpsc::channel(16);
        if let EngineCommand::Cancel { operation_id } = command {
            let _ = tx.try_send(self.ops.cancel(&operation_id));
            return rx;
        }
        let engine = self.clone();
        tokio::spawn(async move {
            tracing::debug!("processing mock command");
            let terminal = match process(&engine, command, &tx).await {
                Ok(()) => Event::Completed,
                Err(e) => Event::Error(e),
            };
            let _ = tx.send(terminal).await;
        });
        rx
    }
}

fn instances() -> Vec<Instance> {
    [
        (
            "prism",
            "Survival",
            Launcher::Prism,
            Loader::Fabric,
            "1.20.1",
            3465,
            "PrismLauncher/instances/Survival/.minecraft",
        ),
        (
            "vanilla",
            "Vanilla",
            Launcher::Vanilla,
            Loader::Vanilla,
            "1.21.1",
            3955,
            ".minecraft",
        ),
        (
            "folder",
            "建築",
            Launcher::Folder,
            Loader::Quilt,
            "1.21",
            3953,
            "Games/建築",
        ),
    ]
    .into_iter()
    .map(
        |(id, name, launcher, loader, release, data_version, root)| Instance {
            id: id.into(),
            name: name.into(),
            launcher,
            loader,
            version: McVersion {
                release: release.into(),
                data_version: Some(data_version),
            },
            root: root.into(),
        },
    )
    .collect()
}
fn lookup(id: &str) -> Result<Instance, EngineError> {
    instances()
        .into_iter()
        .find(|i| i.id == id)
        .ok_or_else(|| EngineError::UnknownInstance(id.into()))
}
fn alternative(project_id: &str, title: &str) -> Alternative {
    Alternative {
        project_id: project_id.into(),
        title: title.into(),
        url: None,
    }
}

fn sodium_status(target: &McVersion) -> UpdateStatus {
    let version = match target.release.as_str() {
        "1.20.1" => "0.5.11",
        "1.21" | "1.21.1" => "0.6.0",
        _ => {
            return UpdateStatus::NoBuildForTarget {
                alternatives: vec![alternative("embeddium", "Embeddium")],
            }
        }
    };
    let file_name = format!("sodium-{version}.jar");
    UpdateStatus::Available {
        version: version.into(),
        version_id: format!("{}-{version}", target.release),
        url: format!("https://example.invalid/{file_name}"),
        file_name,
        sha512: "a".repeat(128),
    }
}

fn mods(instance: &Instance, version: Option<&McVersion>) -> Vec<ModInfo> {
    if instance.loader == Loader::Vanilla {
        return vec![];
    }
    let checking = version.is_some();
    let target = version.unwrap_or(&instance.version);
    [
        ("sodium", "Sodium", "0.5.8", sodium_status(target)),
        ("lithium", "Lithium", "0.11.2", UpdateStatus::Current),
        (
            "oldmap",
            "Old Map",
            "1.0",
            if checking {
                UpdateStatus::NoBuildForTarget {
                    alternatives: vec![alternative("xaero-minimap", "Xaero’s Minimap")],
                }
            } else {
                UpdateStatus::Incompatible
            },
        ),
    ]
    .into_iter()
    .map(|(id, name, installed, status)| ModInfo {
        id: id.into(),
        name: name.into(),
        installed: installed.into(),
        file_name: format!("{id}.jar"),
        project_id: Some(id.into()),
        installed_version_id: Some(format!("{id}-{installed}")),
        status,
    })
    .chain([ModInfo {
        id: "broken.jar".into(),
        name: "broken.jar".into(),
        file_name: "broken.jar".into(),
        installed: String::new(),
        project_id: None,
        installed_version_id: None,
        status: UpdateStatus::Unreadable {
            reason: "Invalid ZIP archive".into(),
        },
    }])
    .collect()
}

fn destination(to: &Destination) -> Result<Instance, EngineError> {
    match to {
        Destination::Existing(id) => lookup(id),
        Destination::NewInstance {
            name,
            version,
            loader,
            launcher,
        } => {
            if name.trim().is_empty()
                || matches!(name.as_str(), "." | "..")
                || name.contains(['/', '\\', ':', '\0'])
            {
                return Err(EngineError::InvalidPlan);
            }
            Ok(Instance {
                id: format!("new:{name}"),
                name: name.clone(),
                root: std::path::Path::new("NewInstances").join(name),
                version: version.clone(),
                loader: *loader,
                launcher: *launcher,
            })
        }
    }
}

fn plan(request: PlanRequest) -> Result<Plan, EngineError> {
    let from = lookup(&request.from)?;
    let to = destination(&request.to)?;
    let target = request.target_version.as_ref().unwrap_or(&to.version);
    if from.id == to.id {
        return Err(EngineError::SameInstance);
    }
    let mut warnings = vec![];
    if matches!((from.version.data_version,target.data_version),(Some(a),Some(b)) if a>b) {
        warnings.push(Warning::Downgrade {
            from: from.version.clone(),
            to: target.clone(),
        });
    }
    let mut actions = vec![];
    for (category, path, size_bytes) in [
        (Category::Worlds, "saves/Meadow", 81000000),
        (Category::Servers, "servers.dat", 1200),
        (Category::Options, "options.txt", 4200),
        (Category::ModConfigs, "config/sodium-options.json", 600),
        (Category::ResourcePacks, "resourcepacks/Sky.zip", 3800000),
        (Category::ShaderPacks, "shaderpacks/Sun.zip", 2400000),
        (Category::Xaero, "XaeroWaypoints/Meadow", 23000),
        (Category::Litematica, "config/litematica.json", 5200),
        (Category::Schematics, "schematics/Castle.litematic", 80000),
        (Category::Screenshots, "screenshots/Sunset.png", 1800000),
        (Category::Mods, "mods/sodium.jar", 940000),
    ] {
        if !request.include.contains(&category) {
            continue;
        }
        let id = format!("{}/{}/{}", from.id, to.id, path);
        let mut destination = to.root.join(path);
        let kind = match category {
            Category::Options | Category::Servers
                if matches!(request.to, Destination::Existing(_)) =>
            {
                warnings.push(Warning::DestinationExists {
                    action_id: id.clone(),
                });
                match request.conflict_policy {
                    ConflictPolicy::Overwrite => ActionKind::Overwrite,
                    ConflictPolicy::Skip => ActionKind::Skip,
                    ConflictPolicy::KeepBoth => {
                        destination = to.root.join(format!("{path}.carryover"));
                        ActionKind::CopyAs
                    }
                }
            }
            Category::Mods if from.loader == Loader::Vanilla => continue,
            Category::Mods
                if request.mod_selection.as_ref().is_some_and(|items| {
                    !items
                        .iter()
                        .any(|item| item.file_name == "sodium.jar" && item.project_id == "sodium")
                }) =>
            {
                continue
            }
            Category::Mods if matches!(to.loader, Loader::Fabric | Loader::Quilt) => {
                match sodium_status(target) {
                    UpdateStatus::Available {
                        version_id,
                        file_name,
                        url,
                        sha512,
                        ..
                    } => {
                        destination = to.root.join("mods").join(file_name);
                        ActionKind::Download {
                            project_id: "sodium".into(),
                            version_id,
                            sha: sha512,
                            url,
                        }
                    }
                    _ => {
                        warnings.push(Warning::ReviewCompatibility {
                            category,
                            entry: None,
                        });
                        ActionKind::Skip
                    }
                }
            }
            Category::Mods | Category::ModConfigs => {
                warnings.push(Warning::ReviewCompatibility {
                    category,
                    entry: None,
                });
                ActionKind::Skip
            }
            _ => ActionKind::Copy,
        };
        actions.push(Action {
            id,
            source: from.root.join(path),
            destination,
            category,
            size_bytes,
            selected: kind != ActionKind::Skip,
            kind,
        });
    }
    // Hash the canonical preview before the user edits selection.
    let mut hash = DefaultHasher::new();
    (&from, &to, &request, &actions, &warnings).hash(&mut hash);
    Ok(Plan {
        fingerprint: format!("mock-v3-{:016x}", hash.finish()),
        request,
        actions,
        warnings,
    })
}

async fn run_actions(
    engine: &MockEngine,
    op: &Operation,
    actions: &[Action],
    continue_on_error: bool,
    tx: &Sender<Event>,
) -> Report {
    let mut report = Report {
        resolved_destinations: Default::default(),
        snapshot_id: Some("mock-backup".into()),
        completed: vec![],
        failed: vec![],
    };
    let mut bytes = 0;
    for action in actions.iter().filter(|a| a.selected) {
        if tx.is_closed() || op.cancelled() {
            break;
        }
        if engine.failure.as_ref() == Some(&action.id) {
            report.failed.push(FailedAction {
                kind: FailureKind::Failed,
                action_id: action.id.clone(),
                reason: "simulated action failure".into(),
            });
            if !continue_on_error {
                break;
            }
            continue;
        }
        for done in [0, action.size_bytes / 2, action.size_bytes] {
            tokio::time::sleep(std::time::Duration::from_millis(15)).await;
            let _ = tx
                .send(Event::Progress {
                    bytes_done: bytes + done,
                    action_id: action.id.clone(),
                    done,
                    total: action.size_bytes,
                    unit: ProgressUnit::Bytes,
                })
                .await;
        }
        bytes += action.size_bytes;
        report.completed.push(action.id.clone());
    }
    report
}

async fn process(
    engine: &MockEngine,
    command: EngineCommand,
    tx: &Sender<Event>,
) -> Result<(), EngineError> {
    use std::sync::atomic::Ordering::SeqCst;
    use EngineCommand::*;
    let op = engine.ops.register();
    match &command {
        Execute { plan, .. } => {
            let selected = plan
                .actions
                .iter()
                .filter(|a| a.selected && a.kind != ActionKind::Skip);
            let _ = tx
                .send(op.start(
                    selected.clone().count() as u64,
                    selected.fold(0u64, |n, a| n.saturating_add(a.size_bytes)),
                ))
                .await;
        }
        Undo { .. } => {
            let _ = tx.send(op.start(0, 0)).await;
        }
        _ => {}
    }
    let event = match command {
        Cancel { .. } => return Err(EngineError::InvalidPlan),
        DeleteSnapshot { snapshot_id, force } => {
            if snapshot_id != "mock-backup" || engine.snapshot.load(SeqCst) == 2 {
                return Err(EngineError::UnknownSnapshot(snapshot_id));
            }
            if !force && engine.snapshot.load(SeqCst) == 0 {
                return Err(EngineError::Failed("snapshot still active".into()));
            }
            engine.snapshot.store(2, SeqCst);
            return Ok(());
        }
        ListSnapshots if engine.snapshot.load(SeqCst) == 2 => Event::Snapshots(vec![]),
        Instances => Event::Instances(instances()),
        ListMinecraftVersions => Event::MinecraftVersions(
            [
                ("26.4", Some(5136)),
                ("1.21.4", Some(4189)),
                ("1.21.1", Some(3955)),
                ("1.21", Some(3953)),
                ("1.20.1", Some(3465)),
            ]
            .into_iter()
            .map(|(release, data_version)| MinecraftVersionInfo {
                version: McVersion {
                    release: release.into(),
                    data_version,
                },
                kind: VersionKind::Release,
            })
            .collect(),
        ),
        Detect { instance } => {
            let _ = lookup(&instance)?;
            Event::Detected(vec![
                DetectedCategory {
                    category: Category::Worlds,
                    entries: 1,
                    files: 1,
                    bytes: 81_000_000,
                },
                DetectedCategory {
                    category: Category::Options,
                    entries: 1,
                    files: 1,
                    bytes: 4_200,
                },
                DetectedCategory {
                    category: Category::Mods,
                    entries: 3,
                    files: 3,
                    bytes: 940_000,
                },
            ])
        }
        Mods { instance } => Event::Mods(mods(&lookup(&instance)?, None)),
        CheckModUpdates { instance, kind, .. } if kind != UpdateKind::Mod => {
            lookup(&instance)?;
            Event::Updates(UpdateResult {
                kind,
                entries: vec![],
            })
        }
        CheckModUpdates {
            instance,
            target_version,
            ..
        } => Event::Mods(mods(&lookup(&instance)?, Some(&target_version))),
        Analyze { .. } | ConfigDiff { .. } | Diagnostics => {
            return Err(EngineError::Failed(
                "command unavailable in MockEngine".into(),
            ))
        }
        ListSnapshots => Event::Snapshots(vec![SnapshotInfo {
            destination_root: None,
            created_new_instance: false,
            id: "mock-backup".into(),
            name: "Before migration".into(),
            created_at_unix_secs: 1_700_000_000,
            completed_count: 2,
            failed_count: 0,
            backup_bytes: 4200,
            written_bytes: 81_004_200,
            can_undo: engine.snapshot.load(SeqCst) == 0,
        }]),
        GetSettings => Event::Settings(engine.settings.lock().unwrap().clone()),
        SetSettings(settings) => {
            *engine.settings.lock().unwrap() = settings.clone();
            Event::Settings(settings)
        }
        Plan(request) => {
            let p = plan(request)?;
            for w in &p.warnings {
                let _ = tx.send(Event::Warning(w.clone())).await;
            }
            Event::PlanReady(p)
        }
        Execute {
            plan: reviewed,
            continue_on_error,
        } => {
            let mut expected = plan(reviewed.request.clone())?;
            for (a, b) in expected.actions.iter_mut().zip(&reviewed.actions) {
                if a.kind != ActionKind::Skip {
                    a.selected = b.selected;
                }
            }
            if expected != reviewed {
                return Err(EngineError::InvalidPlan);
            }
            for stage in [Stage::Backup, Stage::Execute] {
                if tx.send(Event::Stage(stage)).await.is_err() {
                    return Ok(());
                }
            }
            engine.snapshot.store(0, SeqCst);
            let mut report =
                run_actions(engine, &op, &reviewed.actions, continue_on_error, tx).await;
            let root = destination(&reviewed.request.to)?.root;
            for action in &reviewed.actions {
                if report.completed.contains(&action.id) {
                    if let Ok(path) = action.destination.strip_prefix(&root) {
                        report
                            .resolved_destinations
                            .insert(action.id.clone(), path.to_owned());
                    }
                }
            }
            let _ = tx.send(Event::Stage(Stage::Verify)).await;
            Event::Report(report)
        }
        Undo { snapshot_id } => {
            if snapshot_id != "mock-backup" || engine.snapshot.load(SeqCst) == 2 {
                return Err(EngineError::UnknownSnapshot(snapshot_id));
            }
            let _ = tx.send(Event::Stage(Stage::Undo)).await;
            if !op.cancelled() {
                engine.snapshot.store(1, SeqCst);
            }
            Event::Report(Report {
                resolved_destinations: Default::default(),
                snapshot_id: Some(snapshot_id),
                completed: vec![],
                failed: vec![],
            })
        }
    };
    let _ = tx.send(event).await;
    if op.cancelled() {
        return Err(EngineError::Failed("cancelled".into()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn dropping_receiver_finishes_only_current_action() {
        let preview = plan(PlanRequest {
            release_channel: Default::default(),
            mod_selection: None,
            server_remap: Default::default(),
            from: "prism".into(),
            to: Destination::Existing("folder".into()),
            target_version: None,
            include: vec![Category::Worlds, Category::Options],
            conflict_policy: ConflictPolicy::Overwrite,
        })
        .unwrap();
        let (tx, mut rx) = mpsc::channel(1);
        let engine = MockEngine::default();
        let op = engine.ops.register();
        let run = run_actions(&engine, &op, &preview.actions, false, &tx);
        let cancel = async move {
            assert!(matches!(
                rx.recv().await,
                Some(Event::Progress { done: 0, .. })
            ));
            drop(rx);
        };
        let (report, ()) = tokio::join!(run, cancel);
        assert_eq!(report.completed, [preview.actions[0].id.as_str()]);
        assert!(report.failed.is_empty());
    }
}
