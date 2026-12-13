use carryover_types::{EngineError, Instance, ModInfo};
pub trait Provider {
    fn updates(
        &self,
        target: &Instance,
        installed: &[ModInfo],
    ) -> impl std::future::Future<Output = Result<Vec<ModInfo>, EngineError>> + Send;
}
pub trait Modrinth: Provider {}
pub trait CurseForge: Provider {}

mod modrinth;
mod mojang;
pub use modrinth::*;
pub use mojang::*;
