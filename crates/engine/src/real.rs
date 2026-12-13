//! Backend for explicitly registered game roots.
use super::{Engine, Operation, Operations};
use carryover_types::*;
mod planner;
use providers::{Http, ModrinthClient, MojangClient, Provider, RustlsHttp};
use std::cell::Cell;
use std::collections::HashSet;
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};
use tokio::sync::mpsc::{self, Receiver};

pub struct RealEngine<H = RustlsHttp> {
    instances: Arc<[Instance]>,
    client: Arc<ModrinthClient<H>>,
    mojang: Arc<MojangClient<H>>,
    store: Option<backup::Store>,
    ops: Operations,
}

impl RealEngine {
    /// Each root must be the game directory containing the mods subdirectory.
    /// Use a Tokio runtime with I/O and time enabled.
    pub fn new(instances: Vec<Instance>) -> Result<Self, EngineError> {
        Ok(Self::from_parts(instances, RustlsHttp::new()?))
    }
}

impl<H: Http> RealEngine<H> {
    /// Grant permission to create new game directories under an existing,
    /// dedicated parent. Use the same registration again for undo.
    pub fn with_new_instance_parent(mut self, parent: PathBuf) -> Self {
        let mut all = self.instances.to_vec();
        all.push(Instance {
            id: backup::NEW_PARENT.into(),
            name: String::new(),
            root: parent,
            launcher: Launcher::Folder,
            loader: Loader::Unknown,
            version: McVersion {
                release: String::new(),
                data_version: None,
            },
        });
        self.instances = all.into();
        self
    }

    /// Override the trusted app-data store. Use only isolated paths in tests.
    pub fn with_snapshot_store(mut self, store: backup::Store) -> Self {
        self.store = Some(store);
        self
    }

    /// Override the Mojang version manifest cache location (for isolated tests).
    pub fn with_version_cache(mut self, path: Option<PathBuf>) -> Self {
        let mut next = MojangClient::new(self.client.http().clone()).with_cache_path(path);
        // Preserve test-safe explicit cache paths cleanly.
        let _ = &mut next;
        self.mojang = Arc::new(next);
        self
    }

    /// Override the Mojang version manifest cache TTL (for isolated tests).
    pub fn with_version_cache_ttl(
        mut self,
        path: Option<PathBuf>,
        ttl: std::time::Duration,
    ) -> Self {
        self.mojang = Arc::new(
            MojangClient::new(self.client.http().clone())
                .with_cache_path(path)
                .with_ttl(ttl),
        );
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
        handle(&self.instances, &self.client, &self.mojang, command).await
    }

    pub fn with_http(instances: Vec<Instance>, http: H) -> Self {
        let client = Arc::new(ModrinthClient::new(http));
        let mojang = Arc::new(MojangClient::new(client.http().clone()).with_cache_path(None));
        Self {
            store: None,
            ops: Operations::default(),
            instances: instances.into(),
            client,
            mojang,
        }
    }
}

impl RealEngine {
    fn from_parts(instances: Vec<Instance>, http: RustlsHttp) -> Self {
        let client = Arc::new(ModrinthClient::new(http));
        let mojang = Arc::new(MojangClient::new(client.http().clone()));
        Self {
            store: None,
            ops: Operations::default(),
            instances: instances.into(),
            client,
            mojang,
        }
    }
}

struct Sink<H> {
    client: Arc<ModrinthClient<H>>,
    tx: mpsc::Sender<Event>,
    op: Operation,
    started: Cell<bool>,
    bytes: Cell<u64>,
    last: Cell<u64>,
    undo: bool,
}
impl<H: Http> backup::Events for Sink<H> {
    fn download(
        &self,
        url: &str,
        size: u64,
        write: &mut dyn FnMut(&[u8]) -> std::io::Result<()>,
    ) -> std::io::Result<()> {
        // Bound network buffering and keep file writes and blocking event
        // delivery outside the async runtime.
        let (tx, mut rx) = mpsc::channel(2);
        let client = self.client.clone();
        let url = url.to_owned();
        let events = self.tx.clone();
        let task = tokio::spawn(async move {
            tokio::select! {
                _=events.closed()=>Err(EngineError::Failed("cancelled".into())),
                result=client.download_sized(&url,size,tx)=>result,
            }
        });
        while let Some(chunk) = rx.blocking_recv() {
            if let Err(error) = write(&chunk) {
                task.abort();
                return Err(error);
            }
        }
        tokio::runtime::Handle::current()
            .block_on(task)
            .map_err(std::io::Error::other)?
            .map_err(std::io::Error::other)
    }
    fn start(&self, actions: u64, bytes: u64) {
        if !self.started.replace(true) {
            let _ = self.tx.blocking_send(self.op.start(actions, bytes));
        }
    }
    fn emit(&self, mut event: Event) {
        if let Event::Progress {
            unit,
            done,
            bytes_done,
            ..
        } = &mut event
        {
            if *unit == carryover_types::ProgressUnit::Bytes {
                let previous = if self.undo {
                    0
                } else {
                    self.last.replace(*done)
                };
                self.bytes.set(
                    self.bytes
                        .get()
                        .saturating_add(done.saturating_sub(previous)),
                );
            }
            *bytes_done = self.bytes.get();
        }
        let _ = self.tx.blocking_send(event);
    }
    fn boundary(&self) {
        self.last.set(0);
    }
    fn cancelled(&self) -> bool {
        self.tx.is_closed()
    }
    fn stop_requested(&self) -> bool {
        self.cancelled() || self.op.cancelled()
    }
}

fn disk_command(
    store: Option<backup::Store>,
    instances: &[Instance],
    command: EngineCommand,
    sink: &Sink<impl Http>,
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
        EngineCommand::DeleteSnapshot { snapshot_id, force } => {
            store.delete(&snapshot_id, force).map(|_| Event::Completed)
        }
        EngineCommand::ListSnapshots => store.list(instances).map(Event::Snapshots),
        _ => Err(EngineError::InvalidPlan),
    }
}

impl<H: Http> Engine for RealEngine<H> {
    fn submit(&self, command: EngineCommand) -> Receiver<Event> {
        let (tx, rx) = mpsc::channel(2);
        if let EngineCommand::Cancel { operation_id } = command {
            let _ = tx.try_send(self.ops.cancel(&operation_id));
            return rx;
        }
        let instances = self.instances.clone();
        if matches!(
            command,
            EngineCommand::Execute { .. }
                | EngineCommand::Undo { .. }
                | EngineCommand::DeleteSnapshot { .. }
                | EngineCommand::ListSnapshots
        ) {
            let op = self.ops.register();
            let client = self.client.clone();
            let store = self.store.clone();
            tokio::task::spawn_blocking(move || {
                let stream = matches!(
                    command,
                    EngineCommand::Execute { .. } | EngineCommand::Undo { .. }
                );
                let sink = Sink {
                    client,
                    tx,
                    op,
                    started: Cell::default(),
                    bytes: Cell::default(),
                    last: Cell::default(),
                    undo: matches!(command, EngineCommand::Undo { .. }),
                };
                let terminal = match disk_command(store, &instances, command, &sink) {
                    Ok(Event::Completed) => Event::Completed,
                    Ok(event) => {
                        let failed = matches!(&event,Event::Report(r) if !r.failed.is_empty());
                        let _ = sink.tx.blocking_send(event);
                        if sink.op.cancelled() {
                            Event::Error(EngineError::Failed("cancelled".into()))
                        } else if failed {
                            Event::Error(EngineError::Failed(
                                "one or more actions failed; see report".into(),
                            ))
                        } else {
                            Event::Completed
                        }
                    }
                    Err(e) => Event::Error(e),
                };
                if stream {
                    backup::Events::start(&sink, 0, 0);
                }
                let _ = sink.tx.blocking_send(terminal);
            });
            return rx;
        }
        let client = self.client.clone();
        let mojang = self.mojang.clone();
        tokio::spawn(async move {
            let result = tokio::select! {
                biased;
                _ = tx.closed() => return,
                response = handle(&instances, &client, &mojang, command) => response,
            };
            let terminal = match result {
                Ok((event, _)) => {
                    if let Event::PlanReady(p) = &event {
                        for warning in &p.warnings {
                            if tx.send(Event::Warning(warning.clone())).await.is_err() {
                                return;
                            }
                        }
                    }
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
    mojang: &MojangClient<H>,
    command: EngineCommand,
) -> Result<(Event, Vec<PathBuf>), EngineError> {
    let (id, target) = match command {
        EngineCommand::Instances => {
            return Ok((
                Event::Instances(
                    instances
                        .iter()
                        .filter(|i| i.id != backup::NEW_PARENT)
                        .cloned()
                        .collect(),
                ),
                vec![],
            ))
        }
        EngineCommand::ListMinecraftVersions => {
            let list = instances.to_vec();
            let world_data = tokio::task::spawn_blocking(move || {
                migrators::worlds::collect_world_data_versions(&list)
            })
            .await
            .map_err(|e| EngineError::Failed(format!("world version scan failed: {e}")))?;
            let versions = match mojang.fetch_versions().await {
                Ok(manifest) => providers::resolve_versions(&manifest, &world_data),
                Err(error) => {
                    let mut seen = HashSet::new();
                    let fallback: Vec<MinecraftVersionInfo> = instances
                        .iter()
                        .filter(|i| {
                            i.id != backup::NEW_PARENT
                                && !i.version.release.is_empty()
                                && i.version.release != "unknown"
                        })
                        .filter(|i| seen.insert(i.version.release.clone()))
                        .map(|i| MinecraftVersionInfo {
                            version: McVersion {
                                release: i.version.release.clone(),
                                data_version: i.version.data_version.or_else(|| {
                                    providers::lookup_data_version(&i.version.release, &world_data)
                                }),
                            },
                            kind: VersionKind::Release,
                        })
                        .collect();
                    if fallback.is_empty() {
                        return Err(error);
                    }
                    tracing::warn!(%error, "falling back to known instance versions");
                    fallback
                }
            };
            return Ok((Event::MinecraftVersions(versions), vec![]));
        }
        EngineCommand::Detect { instance } => {
            let inst = instances
                .iter()
                .find(|item| item.id == instance && instance != backup::NEW_PARENT)
                .cloned()
                .ok_or(EngineError::UnknownInstance(instance))?;
            let detected = tokio::task::spawn_blocking(move || migrators::detect_all(&inst))
                .await
                .map_err(|e| EngineError::Failed(format!("detect task: {e}")))??;
            return Ok((Event::Detected(detected), vec![]));
        }
        EngineCommand::Mods { instance } => (instance, None),
        EngineCommand::CheckModUpdates {
            instance,
            target_version,
        } => (instance, Some(target_version)),
        EngineCommand::Plan(request) => {
            return Ok((
                Event::PlanReady(planner::plan(instances, client, request).await?),
                vec![],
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
        .find(|item| item.id == id && id != backup::NEW_PARENT)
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
