//! Each submission owns its event stream. Submit from a Tokio runtime.
use carryover_types::*;
use tokio::sync::mpsc::{self, Receiver, Sender};

pub trait Engine: Send + Sync {
    fn submit(&self, command: EngineCommand) -> Receiver<Event>;
}

#[derive(Default, Clone, Copy)]
pub struct MockEngine;

impl Engine for MockEngine {
    fn submit(&self, command: EngineCommand) -> Receiver<Event> {
        let (tx, rx) = mpsc::channel(16);
        tokio::spawn(async move {
            tracing::debug!("processing mock command");
            let terminal = match process(command, &tx).await {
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
fn plan(request: PlanRequest) -> Result<Plan, EngineError> {
    let from = lookup(&request.from)?;
    let to = lookup(&request.to)?;
    if from.id == to.id {
        return Err(EngineError::SameInstance);
    }
    let mut warnings = vec![];
    if matches!((from.version.data_version,to.version.data_version),(Some(a),Some(b)) if a>b) {
        warnings.push(Warning::Downgrade {
            from: from.version,
            to: to.version,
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
        let kind = match category {
            Category::Options | Category::Servers => {
                warnings.push(Warning::DestinationExists {
                    action_id: id.clone(),
                });
                ActionKind::Overwrite
            }
            Category::Mods | Category::ModConfigs => {
                warnings.push(Warning::ReviewCompatibility { category });
                ActionKind::Skip
            }
            _ => ActionKind::Copy,
        };
        actions.push(Action {
            id,
            kind,
            source: from.root.join(path),
            destination: to.root.join(path),
            category,
            size_bytes,
            selected: kind != ActionKind::Skip,
        });
    }
    Ok(Plan {
        request,
        actions,
        warnings,
    })
}

async fn process(command: EngineCommand, tx: &Sender<Event>) -> Result<(), EngineError> {
    use EngineCommand::*;
    let event = match command {
        Instances => Event::Instances(instances()),
        Mods { instance } => {
            let i = lookup(&instance)?;
            Event::Mods(if i.loader == Loader::Vanilla {
                vec![]
            } else {
                [
                    (
                        "sodium",
                        "Sodium",
                        "0.5.8",
                        UpdateStatus::Available {
                            version: "0.5.11".into(),
                        },
                    ),
                    ("lithium", "Lithium", "0.11.2", UpdateStatus::Current),
                    ("oldmap", "Old Map", "1.0", UpdateStatus::Incompatible),
                ]
                .into_iter()
                .map(|(id, name, installed, status)| ModInfo {
                    id: id.into(),
                    name: name.into(),
                    installed: installed.into(),
                    status,
                })
                .collect()
            })
        }
        Plan(request) => {
            let p = plan(request)?;
            for w in &p.warnings {
                let _ = tx.send(Event::Warning(w.clone())).await;
            }
            Event::PlanReady(p)
        }
        Execute(reviewed) => {
            let mut expected = plan(reviewed.request.clone())?;
            for (a, b) in expected.actions.iter_mut().zip(&reviewed.actions) {
                if a.kind != ActionKind::Skip {
                    a.selected = b.selected;
                }
            }
            if expected != reviewed {
                return Err(EngineError::InvalidPlan);
            }
            let mut completed = vec![];
            for stage in [Stage::Backup, Stage::Execute, Stage::Verify] {
                if tx.send(Event::Stage(stage)).await.is_err() {
                    return Ok(());
                }
                if stage != Stage::Execute {
                    continue;
                }
                for a in reviewed.actions.iter().filter(|a| a.selected) {
                    for done in [0, a.size_bytes / 2, a.size_bytes] {
                        tokio::time::sleep(std::time::Duration::from_millis(15)).await;
                        if tx
                            .send(Event::Progress {
                                action_id: a.id.clone(),
                                done,
                                total: a.size_bytes,
                                unit: ProgressUnit::Bytes,
                            })
                            .await
                            .is_err()
                        {
                            return Ok(());
                        }
                    }
                    completed.push(a.id.clone());
                }
            }
            Event::Report(Report {
                snapshot_id: Some("mock-backup".into()),
                completed,
            })
        }
        Undo { snapshot_id } => {
            if snapshot_id != "mock-backup" {
                return Err(EngineError::UnknownSnapshot(snapshot_id));
            }
            let _ = tx.send(Event::Stage(Stage::Undo)).await;
            Event::Report(Report {
                snapshot_id: Some(snapshot_id),
                completed: vec![],
            })
        }
    };
    let _ = tx.send(event).await;
    Ok(())
}
