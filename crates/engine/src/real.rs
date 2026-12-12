//! Read-only backend for explicitly registered game roots.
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
}

impl RealEngine {
    /// Each root must be the game directory containing the mods subdirectory.
    /// Use a Tokio runtime with I/O and time enabled.
    pub fn new(instances: Vec<Instance>) -> Result<Self, EngineError> {
        Ok(Self::with_http(instances, RustlsHttp::new()?))
    }
}

impl<H: Http> RealEngine<H> {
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
            instances: instances.into(),
            client: Arc::new(ModrinthClient::new(http)),
        }
    }
}

impl<H: Http> Engine for RealEngine<H> {
    fn submit(&self, command: EngineCommand) -> Receiver<Event> {
        let (tx, rx) = mpsc::channel(2);
        let instances = self.instances.clone();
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
        _ => {
            return Err(EngineError::Failed(
                "read-only backend supports instance and mod queries only".into(),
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
