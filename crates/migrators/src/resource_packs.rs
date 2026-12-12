use super::{Category, Migrator};
pub struct ResourcePacks;
impl Migrator for ResourcePacks {
    fn id(&self) -> Category {
        Category::ResourcePacks
    }
}
