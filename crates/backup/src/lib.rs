use carryover_types::{EngineError, Plan};
pub trait Snapshot {
    fn snapshot(&self, reviewed: &Plan) -> Result<String, EngineError>;
}
pub trait Undo {
    fn undo(&self, snapshot_id: &str) -> Result<(), EngineError>;
}
