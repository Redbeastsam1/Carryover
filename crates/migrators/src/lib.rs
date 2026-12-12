use carryover_types::{Action, Category, EngineError, Instance, Plan, PlanRequest};

pub trait Migrator: Send + Sync {
    fn id(&self) -> Category;
    fn detect(&self, _source: &Instance) -> Result<bool, EngineError> {
        Ok(false)
    }
    fn plan(&self, request: &PlanRequest) -> Result<Plan, EngineError> {
        Ok(Plan {
            fingerprint: String::new(),
            request: request.clone(),
            actions: vec![],
            warnings: vec![],
        })
    }
    /// Only called after backup. Stubs must never claim to have copied data.
    fn apply(&self, _action: &Action) -> Result<(), EngineError> {
        Err(EngineError::Failed("migrator unavailable".into()))
    }
}

pub mod litematica;
pub mod mod_configs;
pub mod options;
pub mod resource_packs;
pub mod schematics;
pub mod screenshots;
pub mod servers;
pub mod shader_packs;
pub mod worlds;
pub mod xaero;

pub static REGISTRY: &[&dyn Migrator] = &[
    &worlds::Worlds,
    &servers::Servers,
    &options::Options,
    &mod_configs::ModConfigs,
    &resource_packs::ResourcePacks,
    &shader_packs::ShaderPacks,
    &xaero::Xaero,
    &litematica::Litematica,
    &schematics::Schematics,
    &screenshots::Screenshots,
];
