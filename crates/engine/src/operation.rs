use carryover_types::*;
use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, Mutex,
    },
};

#[derive(Default, Clone)]
pub(super) struct Operations(Arc<Mutex<HashMap<String, Arc<AtomicBool>>>>);
pub(super) struct Operation {
    owner: Operations,
    id: String,
    stop: Arc<AtomicBool>,
}
impl Operations {
    pub fn register(&self) -> Operation {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let id = NEXT.fetch_add(1, Ordering::Relaxed).to_string();
        let stop = Arc::default();
        self.0.lock().unwrap().insert(id.clone(), Arc::clone(&stop));
        Operation {
            owner: self.clone(),
            id,
            stop,
        }
    }
    pub fn cancel(&self, id: &str) -> Event {
        if let Some(stop) = self.0.lock().unwrap().get(id) {
            stop.store(true, Ordering::Release);
            Event::Completed
        } else {
            Event::Error(EngineError::Failed("unknown operation".into()))
        }
    }
}
impl Operation {
    pub fn cancelled(&self) -> bool {
        self.stop.load(Ordering::Acquire)
    }
    pub fn start(&self, total_actions: u64, total_bytes: u64) -> Event {
        Event::Started {
            operation_id: self.id.clone(),
            total_actions,
            total_bytes,
        }
    }
}
impl Drop for Operation {
    fn drop(&mut self) {
        self.owner.0.lock().unwrap().remove(&self.id);
    }
}
