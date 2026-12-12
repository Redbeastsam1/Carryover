use std::collections::HashMap;
use std::future::poll_fn;
use std::sync::Arc;
use std::task::Poll;
use std::thread::JoinHandle;

use carryover_types::{EngineCommand, EngineError, Event, Instance, InstanceId, Launcher, Loader};
use engine::Engine;
use tokio::sync::mpsc;

use crate::Screen;

pub type OpId = u64;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstanceView {
    pub id: InstanceId,
    pub name: String,
    pub version: String,
    pub loader: String,
    pub launcher: String,
    pub selected: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstancesView {
    pub items: Vec<InstanceView>,
    pub loading: bool,
    pub error: Option<String>,
    pub current_name: String,
    pub current_meta: String,
}

#[derive(Debug, Clone, PartialEq)]
pub enum UiUpdate {
    ScreenChanged(Screen),
    Error(Option<String>),
    Instances(InstancesView),
}

pub trait UiSink: Send + Sync + 'static {
    fn dispatch(&self, update: UiUpdate);
}

#[derive(Debug)]
pub enum ControllerCommand {
    Navigate(Screen),
    DismissError,
    LoadInstances,
    CancelInstancesLoad,
    SelectInstance(InstanceId),
}

struct ActiveOperation {
    rx: mpsc::Receiver<Event>,
}

struct WorkerState {
    engine: Arc<dyn Engine>,
    sink: Arc<dyn UiSink>,
    active_receivers: HashMap<OpId, ActiveOperation>,
    next_op_id: OpId,
    round_robin: usize,
    current_screen: Screen,
    instances: Vec<Instance>,
    instances_loading: bool,
    instances_error: Option<String>,
    latest_instances_op: Option<OpId>,
    current_instance_id: Option<InstanceId>,
}

impl WorkerState {
    fn new(engine: Arc<dyn Engine>, sink: Arc<dyn UiSink>) -> Self {
        Self {
            engine,
            sink,
            active_receivers: HashMap::new(),
            next_op_id: 1,
            round_robin: 0,
            current_screen: Screen::Home,
            instances: Vec::new(),
            instances_loading: false,
            instances_error: None,
            latest_instances_op: None,
            current_instance_id: None,
        }
    }

    fn submit(&mut self, command: EngineCommand) -> OpId {
        let op_id = self.next_op_id;
        self.next_op_id += 1;
        let rx = self.engine.submit(command);
        self.active_receivers.insert(op_id, ActiveOperation { rx });
        op_id
    }

    fn current_instance(&self) -> Option<&Instance> {
        let current_id = self.current_instance_id.as_deref()?;
        self.instances.iter().find(|i| i.id == current_id)
    }

    fn build_instances_view(&self) -> InstancesView {
        let items = self
            .instances
            .iter()
            .map(|inst| InstanceView {
                id: inst.id.clone(),
                name: inst.name.clone(),
                version: inst.version.release.clone(),
                loader: format_loader(inst.loader).to_owned(),
                launcher: format_launcher(inst.launcher).to_owned(),
                selected: self.current_instance_id.as_deref() == Some(inst.id.as_str()),
            })
            .collect();

        let (current_name, current_meta) = match self.current_instance() {
            Some(inst) => (
                inst.name.clone(),
                format!(
                    "{} · {} · {}",
                    inst.version.release,
                    format_loader(inst.loader),
                    format_launcher(inst.launcher)
                ),
            ),
            None => (String::new(), String::new()),
        };

        InstancesView {
            items,
            loading: self.instances_loading,
            error: self.instances_error.clone(),
            current_name,
            current_meta,
        }
    }

    fn emit_instances(&self) {
        self.sink
            .dispatch(UiUpdate::Instances(self.build_instances_view()));
    }

    fn handle_command(&mut self, cmd: ControllerCommand) {
        match cmd {
            ControllerCommand::Navigate(screen) => {
                self.current_screen = screen;
                self.sink.dispatch(UiUpdate::ScreenChanged(screen));
            }
            ControllerCommand::DismissError => {
                self.sink.dispatch(UiUpdate::Error(None));
            }
            ControllerCommand::LoadInstances => {
                self.instances_loading = true;
                self.instances_error = None;
                let op_id = self.submit(EngineCommand::Instances);
                self.latest_instances_op = Some(op_id);
                self.emit_instances();
            }
            ControllerCommand::CancelInstancesLoad => {
                if let Some(op_id) = self.latest_instances_op.take() {
                    // Dropping the receiver cancels the in-flight engine operation.
                    self.active_receivers.remove(&op_id);
                    self.instances_loading = false;
                    self.emit_instances();
                }
            }
            ControllerCommand::SelectInstance(id) => {
                if self.instances.iter().any(|i| i.id == id) {
                    self.current_instance_id = Some(id);
                    self.emit_instances();
                }
            }
        }
    }

    fn handle_event(&mut self, op_id: OpId, event: Event) {
        match event {
            Event::Instances(rows) => {
                if self.latest_instances_op == Some(op_id) {
                    self.instances = rows;
                    if let Some(selected) = &self.current_instance_id {
                        if !self.instances.iter().any(|i| &i.id == selected) {
                            self.current_instance_id = None;
                        }
                    }
                    self.emit_instances();
                }
            }
            Event::Completed => {
                self.active_receivers.remove(&op_id);
                if self.latest_instances_op == Some(op_id) {
                    self.latest_instances_op = None;
                    self.instances_loading = false;
                    self.instances_error = None;
                    self.emit_instances();
                }
            }
            Event::Error(err) => {
                self.active_receivers.remove(&op_id);
                let message = err.to_string();
                self.report_error(err);
                if self.latest_instances_op == Some(op_id) {
                    self.latest_instances_op = None;
                    self.instances_loading = false;
                    self.instances_error = Some(message);
                    self.emit_instances();
                }
            }
            _ => {}
        }
    }

    fn handle_stream_closed(&mut self, op_id: OpId) {
        self.active_receivers.remove(&op_id);
        if self.latest_instances_op == Some(op_id) {
            self.latest_instances_op = None;
            self.instances_loading = false;
            self.emit_instances();
        }
    }

    fn report_error(&self, err: EngineError) {
        self.sink.dispatch(UiUpdate::Error(Some(err.to_string())));
    }
}

pub fn format_loader(loader: Loader) -> &'static str {
    match loader {
        Loader::Vanilla => "Vanilla",
        Loader::Fabric => "Fabric",
        Loader::Quilt => "Quilt",
        Loader::Forge => "Forge",
        Loader::NeoForge => "NeoForge",
    }
}

pub fn format_launcher(launcher: Launcher) -> &'static str {
    match launcher {
        Launcher::Prism => "Prism",
        Launcher::Vanilla => "Vanilla",
        Launcher::Folder => "Folder",
    }
}

/// App-level controller owning the engine, tokio worker thread, and active event receivers.
pub struct AppController {
    #[allow(dead_code)]
    engine: Arc<dyn Engine>,
    cmd_tx: Option<mpsc::UnboundedSender<ControllerCommand>>,
    worker: Option<JoinHandle<()>>,
}

impl AppController {
    pub fn new(engine: Arc<dyn Engine>, sink: Arc<dyn UiSink>) -> Result<Self, std::io::Error> {
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
        let worker_engine = Arc::clone(&engine);
        let (ready_tx, ready_rx) = std::sync::mpsc::channel();

        let worker = std::thread::Builder::new()
            .name("carryover-engine-worker".into())
            .spawn(move || {
                let rt = match tokio::runtime::Builder::new_current_thread()
                    .enable_time()
                    .build()
                {
                    Ok(rt) => {
                        let _ = ready_tx.send(Ok(()));
                        rt
                    }
                    Err(err) => {
                        let _ = ready_tx.send(Err(err));
                        return;
                    }
                };
                rt.block_on(run_worker(worker_engine, sink, cmd_rx));
            })?;

        match ready_rx.recv() {
            Ok(Ok(())) => Ok(Self {
                engine,
                cmd_tx: Some(cmd_tx),
                worker: Some(worker),
            }),
            Ok(Err(err)) => {
                let _ = worker.join();
                Err(err)
            }
            Err(_) => {
                let _ = worker.join();
                Err(std::io::Error::other("engine worker failed to initialize"))
            }
        }
    }

    pub fn send(&self, cmd: ControllerCommand) {
        if let Some(tx) = &self.cmd_tx {
            let _ = tx.send(cmd);
        }
    }
}

impl Drop for AppController {
    fn drop(&mut self) {
        drop(self.cmd_tx.take());
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

async fn poll_next_event(state: &mut WorkerState) -> Option<(OpId, Option<Event>)> {
    if state.active_receivers.is_empty() {
        return None;
    }

    poll_fn(|cx| {
        let ids: Vec<OpId> = state.active_receivers.keys().copied().collect();
        let len = ids.len();
        if len == 0 {
            return Poll::Pending;
        }
        let start = state.round_robin % len;
        for offset in 0..len {
            let op_id = ids[(start + offset) % len];
            if let Some(op) = state.active_receivers.get_mut(&op_id) {
                if let Poll::Ready(event) = op.rx.poll_recv(cx) {
                    state.round_robin = state.round_robin.wrapping_add(1);
                    return Poll::Ready(Some((op_id, event)));
                }
            }
        }
        Poll::Pending
    })
    .await
}

async fn run_worker(
    engine: Arc<dyn Engine>,
    sink: Arc<dyn UiSink>,
    mut cmd_rx: mpsc::UnboundedReceiver<ControllerCommand>,
) {
    let mut state = WorkerState::new(engine, sink);

    loop {
        if state.active_receivers.is_empty() {
            match cmd_rx.recv().await {
                Some(cmd) => state.handle_command(cmd),
                None => break,
            }
        } else {
            tokio::select! {
                cmd = cmd_rx.recv() => {
                    match cmd {
                        Some(cmd) => state.handle_command(cmd),
                        None => break,
                    }
                }
                ev = poll_next_event(&mut state) => {
                    if let Some((op_id, maybe_event)) = ev {
                        match maybe_event {
                            Some(event) => state.handle_event(op_id, event),
                            None => state.handle_stream_closed(op_id),
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use carryover_types::McVersion;
    use engine::MockEngine;
    use std::path::PathBuf;
    use std::sync::Mutex;

    struct FailingEngine;
    impl Engine for FailingEngine {
        fn submit(&self, _command: EngineCommand) -> mpsc::Receiver<Event> {
            let (tx, rx) = mpsc::channel(4);
            tokio::spawn(async move {
                let _ = tx
                    .send(Event::Error(EngineError::Failed(
                        "simulated scan error".into(),
                    )))
                    .await;
            });
            rx
        }
    }

    struct RecordingSink {
        updates: Mutex<Vec<UiUpdate>>,
    }

    impl RecordingSink {
        fn new() -> Self {
            Self {
                updates: Mutex::new(Vec::new()),
            }
        }

        fn take(&self) -> Vec<UiUpdate> {
            std::mem::take(&mut *self.updates.lock().unwrap())
        }
    }

    impl UiSink for RecordingSink {
        fn dispatch(&self, update: UiUpdate) {
            self.updates.lock().unwrap().push(update);
        }
    }

    async fn drain_one(state: &mut WorkerState) {
        while !state.active_receivers.is_empty() {
            let (id, ev) = poll_next_event(state).await.unwrap();
            match ev {
                Some(event) => state.handle_event(id, event),
                None => state.handle_stream_closed(id),
            }
        }
    }

    #[tokio::test]
    async fn load_and_select_instances_tracks_current_instance() {
        let sink = Arc::new(RecordingSink::new());
        let engine: Arc<dyn Engine> = Arc::new(MockEngine::default());
        let mut state = WorkerState::new(engine, sink.clone());

        state.handle_command(ControllerCommand::LoadInstances);
        assert_eq!(state.active_receivers.len(), 1);
        drain_one(&mut state).await;
        assert!(state.active_receivers.is_empty());

        state.handle_command(ControllerCommand::SelectInstance("prism".into()));
        let updates = sink.take();
        let last = match updates.last().unwrap() {
            UiUpdate::Instances(view) => view,
            other => panic!("unexpected update: {other:?}"),
        };
        assert!(!last.loading);
        assert_eq!(last.error, None);
        assert_eq!(last.current_name, "Survival");
        assert_eq!(last.current_meta, "1.20.1 · Fabric · Prism");
        assert_eq!(last.items.len(), 3);
        assert!(
            last.items
                .iter()
                .find(|i| i.id == "prism")
                .unwrap()
                .selected
        );
        assert!(
            !last
                .items
                .iter()
                .find(|i| i.id == "vanilla")
                .unwrap()
                .selected
        );
    }

    #[tokio::test]
    async fn engine_error_surfaces_in_banner_and_home_error_state() {
        let sink = Arc::new(RecordingSink::new());
        let mut state = WorkerState::new(Arc::new(FailingEngine), sink.clone());

        state.handle_command(ControllerCommand::LoadInstances);
        drain_one(&mut state).await;

        let updates = sink.take();
        assert!(updates.iter().any(|u| {
            matches!(
                u,
                UiUpdate::Error(Some(msg)) if msg == "operation failed: simulated scan error"
            )
        }));
        let last = match updates.last().unwrap() {
            UiUpdate::Instances(view) => view,
            other => panic!("unexpected update: {other:?}"),
        };
        assert!(!last.loading);
        assert_eq!(
            last.error.as_deref(),
            Some("operation failed: simulated scan error")
        );
    }

    #[test]
    fn instance_formatting_handles_unicode_names() {
        let inst = Instance {
            id: "folder".into(),
            name: "建築".into(),
            root: PathBuf::from("Games/建築"),
            launcher: Launcher::Folder,
            loader: Loader::Quilt,
            version: McVersion {
                release: "1.21".into(),
                data_version: Some(3953),
            },
        };
        assert_eq!(format_loader(inst.loader), "Quilt");
        assert_eq!(format_launcher(inst.launcher), "Folder");
    }
}
