use super::{Category, Migrator};
pub struct ShaderPacks;
impl Migrator for ShaderPacks {
    fn id(&self) -> Category {
        Category::ShaderPacks
    }
}
