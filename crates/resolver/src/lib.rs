use carryover_types::{EngineError, Instance, ModInfo};
pub trait Resolver {
    fn compatible(&self, item: &ModInfo, target: &Instance) -> Option<bool>;
    fn resolve_dependencies(
        &self,
        items: &[ModInfo],
        target: &Instance,
    ) -> Result<Vec<ModInfo>, EngineError>;
}
