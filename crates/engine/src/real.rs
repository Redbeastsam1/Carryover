//! Backend for explicitly registered game roots.
use super::Engine;
use carryover_types::{
    EngineCommand, EngineError, Event, Instance, McVersion, ModInfo, UpdateStatus,
};
use providers::{Http, ModrinthClient, Provider, RustlsHttp};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};
use tokio::sync::mpsc::{self, Receiver};

pub struct RealEngine<H = RustlsHttp> {
    instances: Arc<[Instance]>,
    client: Arc<ModrinthClient<H>>,
    store: Option<backup::Store>,
}

impl RealEngine {
    /// Each root must be the game directory containing the mods subdirectory.
    /// Use a Tokio runtime with I/O and time enabled.
    pub fn new(instances: Vec<Instance>) -> Result<Self, EngineError> {
        Ok(Self::with_http(instances, RustlsHttp::new()?))
    }
}

impl<H: Http> RealEngine<H> {
    /// Override the trusted app-data store. Use only isolated paths in tests.
    pub fn with_snapshot_store(mut self, store: backup::Store) -> Self {
        self.store = Some(store);
        self
    }

    /// Read-only helper for hand-built plans. Use a blocking worker on UI paths.
    pub fn fingerprint(&self, plan: &carryover_types::Plan) -> Result<String, EngineError> {
        backup::fingerprint(&self.instances, plan)
    }

    /// The path at each index belongs to the corresponding Mods row from
    /// this scan, including multi-mod archives and unreadable entries.
    pub async fn query_with_files(
        &self,
        command: EngineCommand,
    ) -> Result<(Event, Vec<PathBuf>), EngineError> {
        handle(&self.instances, &self.client, command).await
    }

    pub fn with_http(instances: Vec<Instance>, http: H) -> Self {
        Self {
            store: None,
            instances: instances.into(),
            client: Arc::new(ModrinthClient::new(http)),
        }
    }
}

struct Sink(mpsc::Sender<Event>);
impl backup::Events for Sink {
    fn emit(&self, event: Event) {
        let _ = self.0.blocking_send(event);
    }
    fn cancelled(&self) -> bool {
        self.0.is_closed()
    }
}

fn disk_command(
    store: Option<backup::Store>,
    instances: &[Instance],
    command: EngineCommand,
    sink: &Sink,
) -> Result<Event, EngineError> {
    let store = match store {
        Some(store) => store,
        None => backup::Store::app_data().map_err(|e| EngineError::Failed(e.to_string()))?,
    };
    match command {
        EngineCommand::Execute {
            plan,
            continue_on_error,
        } => store
            .execute(instances, &plan, continue_on_error, sink)
            .map(Event::Report),
        EngineCommand::Undo { snapshot_id } => {
            store.undo(instances, &snapshot_id, sink).map(Event::Report)
        }
        EngineCommand::ListSnapshots => store.list(instances).map(Event::Snapshots),
        _ => Err(EngineError::InvalidPlan),
    }
}

impl<H: Http> Engine for RealEngine<H> {
    fn submit(&self, command: EngineCommand) -> Receiver<Event> {
        let (tx, rx) = mpsc::channel(2);
        let instances = self.instances.clone();
        if matches!(
            command,
            EngineCommand::Execute { .. }
                | EngineCommand::Undo { .. }
                | EngineCommand::ListSnapshots
        ) {
            let store = self.store.clone();
            tokio::task::spawn_blocking(move || {
                let sink = Sink(tx);
                let terminal = match disk_command(store, &instances, command, &sink) {
                    Ok(event) => {
                        let failed = matches!(&event,Event::Report(r) if !r.failed.is_empty());
                        let _ = sink.0.blocking_send(event);
                        if failed {
                            Event::Error(EngineError::Failed(
                                "one or more actions failed; see report".into(),
                            ))
                        } else {
                            Event::Completed
                        }
                    }
                    Err(e) => Event::Error(e),
                };
                let _ = sink.0.blocking_send(terminal);
            });
            return rx;
        }
        let client = self.client.clone();
        tokio::spawn(async move {
            let result = tokio::select! {
                biased;
                _ = tx.closed() => return,
                response = handle(&instances, &client, command) => response,
            };
            let terminal = match result {
                Ok((event, _)) => {
                    if tx.send(event).await.is_err() {
                        return;
                    }
                    Event::Completed
                }
                Err(e) => Event::Error(e),
            };
            let _ = tx.send(terminal).await;
        });
        rx
    }
}

async fn handle<H: Http>(
    instances: &[Instance],
    client: &ModrinthClient<H>,
    command: EngineCommand,
) -> Result<(Event, Vec<PathBuf>), EngineError> {
    let (id, target) = match command {
        EngineCommand::Instances => return Ok((Event::Instances(instances.to_vec()), vec![])),
        EngineCommand::Mods { instance } => (instance, None),
        EngineCommand::CheckModUpdates {
            instance,
            target_version,
        } => (instance, Some(target_version)),
        EngineCommand::Plan(_) => {
            return Err(EngineError::Failed(
                "real folder planning is not implemented yet".into(),
            ))
        }
        _ => {
            return Err(EngineError::Failed(
                "use submit for snapshot and execution commands".into(),
            ))
        }
    };
    let instance = instances
        .iter()
        .find(|item| item.id == id)
        .ok_or(EngineError::UnknownInstance(id))?;
    check(instance, client, target).await
}

#[derive(Default)]
struct Installed {
    rows: Vec<ModInfo>,
    hashes: Vec<String>,
    files: Vec<PathBuf>,
    unreadable: Vec<(PathBuf, ModInfo)>,
}

fn scan(root: &Path, loader: carryover_types::Loader) -> std::io::Result<Installed> {
    let mut installed = Installed::default();
    for entry in scanner::scan_mods(&root.join("mods"))? {
        let file = entry.path.file_name().unwrap_or_default();
        let file_name = file
            .to_str()
            .map(str::to_owned)
            .unwrap_or_else(|| format!("{file:?}"));
        let jar = match entry.result {
            Ok(jar) => jar,
            Err(error) => {
                tracing::warn!(?file, %error, "unable to scan mod");
                installed.unreadable.push((
                    entry.path,
                    ModInfo {
                        id: file_name.clone(),
                        name: file_name.clone(),
                        file_name,
                        project_id: None,
                        installed_version_id: None,
                        installed: String::new(),
                        status: UpdateStatus::Unreadable {
                            reason: error.to_string(),
                        },
                    },
                ));
                continue;
            }
        };
        let has_native = jar.mods.iter().any(|m| m.loader == loader);
        for meta in jar.mods {
            if has_native && meta.loader != loader {
                continue;
            }
            installed.files.push(entry.path.clone());
            installed.hashes.push(jar.sha512.clone());
            installed.rows.push(ModInfo {
                id: meta.id,
                file_name: file_name.clone(),
                project_id: None,
                installed_version_id: None,
                name: meta.name,
                installed: meta.version,
                status: UpdateStatus::Unknown,
            });
        }
    }
    Ok(installed)
}

async fn check<H: Http>(
    instance: &Instance,
    client: &ModrinthClient<H>,
    target: Option<McVersion>,
) -> Result<(Event, Vec<PathBuf>), EngineError> {
    let root = instance.root.clone();
    let loader = instance.loader;
    let mut installed = tokio::task::spawn_blocking(move || scan(&root, loader))
        .await
        .map_err(|e| EngineError::Failed(format!("scan task: {e}")))?
        .map_err(|e| EngineError::Failed(format!("mods directory: {e}")))?;
    if let Some(version) = target {
        let target = Instance {
            version,
            ..instance.clone()
        };
        installed.rows = client
            .with_hashes(installed.hashes)
            .updates(&target, &installed.rows)
            .await?;
    }
    for (path, row) in installed.unreadable {
        installed.files.push(path);
        installed.rows.push(row);
    }
    Ok((Event::Mods(installed.rows), installed.files))
}
