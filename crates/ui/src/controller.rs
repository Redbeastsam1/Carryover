use std::collections::HashMap;
use std::future::poll_fn;
use std::sync::Arc;
use std::task::Poll;
use std::thread::JoinHandle;

use carryover_types::{EngineCommand, EngineError, Event};
use engine::Engine;
use tokio::sync::mpsc;

use crate::Screen;

pub type OpId = u64;

#[derive(Debug, Clone, PartialEq)]
pub enum UiUpdate {
    ScreenChanged(Screen),
    Error(Option<String>),
}

pub trait UiSink: Send + Sync + 'static {
    fn dispatch(&self, update: UiUpdate);
}

#[derive(Debug)]
pub enum ControllerCommand {
    Navigate(Screen),
    DismissError,
    #[allow(dead_code)]
    CancelOperation(OpId),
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
        }
    }

    #[allow(dead_code)]
    fn submit(&mut self, command: EngineCommand) -> OpId {
        let op_id = self.next_op_id;
        self.next_op_id += 1;
        let rx = self.engine.submit(command);
        self.active_receivers.insert(op_id, ActiveOperation { rx });
        op_id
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
            ControllerCommand::CancelOperation(op_id) => {
                // Dropping the receiver explicitly cancels the in-flight engine operation.
                self.active_receivers.remove(&op_id);
            }
        }
    }

    fn handle_event(&mut self, op_id: OpId, event: Event) {
        let terminal = matches!(event, Event::Completed | Event::Error(_));
        if let Event::Error(err) = event {
            self.report_error(err);
        }
        if terminal {
            self.active_receivers.remove(&op_id);
        }
    }

    fn report_error(&self, err: EngineError) {
        self.sink.dispatch(UiUpdate::Error(Some(err.to_string())));
    }
}

/// App-level controller owning the engine, tokio worker thread, and active event receivers.
pub struct AppController {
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

    #[allow(dead_code)]
    pub fn engine(&self) -> &Arc<dyn Engine> {
        &self.engine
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
                            None => {
                                state.active_receivers.remove(&op_id);
                            }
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
    use std::sync::Mutex;

    struct DummyEngine;
    impl Engine for DummyEngine {
        fn submit(&self, _command: EngineCommand) -> mpsc::Receiver<Event> {
            let (tx, rx) = mpsc::channel(4);
            tokio::spawn(async move {
                let _ = tx.send(Event::Error(EngineError::InvalidPlan)).await;
            });
            rx
        }
    }

    struct RecordingSink {
        updates: Mutex<Vec<UiUpdate>>,
    }

    impl UiSink for RecordingSink {
        fn dispatch(&self, update: UiUpdate) {
            self.updates.lock().unwrap().push(update);
        }
    }

    #[test]
    fn navigation_and_error_updates_dispatch_without_blocking() {
        let sink = Arc::new(RecordingSink {
            updates: Mutex::new(Vec::new()),
        });
        let controller = AppController::new(Arc::new(DummyEngine), sink.clone()).unwrap();
        controller.send(ControllerCommand::Navigate(Screen::Mods));
        controller.send(ControllerCommand::DismissError);
        drop(controller);

        let updates = sink.updates.lock().unwrap();
        assert_eq!(
            updates.as_slice(),
            &[UiUpdate::ScreenChanged(Screen::Mods), UiUpdate::Error(None)]
        );
    }

    #[tokio::test]
    async fn active_receiver_stays_alive_until_terminal_event() {
        let sink = Arc::new(RecordingSink {
            updates: Mutex::new(Vec::new()),
        });
        let mut state = WorkerState::new(Arc::new(DummyEngine), sink.clone());
        let op_id = state.submit(EngineCommand::Instances);
        assert!(state.active_receivers.contains_key(&op_id));

        let (id, ev) = poll_next_event(&mut state).await.unwrap();
        assert_eq!(id, op_id);
        state.handle_event(id, ev.unwrap());
        assert!(!state.active_receivers.contains_key(&op_id));
        assert_eq!(
            sink.updates.lock().unwrap().as_slice(),
            &[UiUpdate::Error(Some("invalid or stale plan".into()))]
        );
    }
}
