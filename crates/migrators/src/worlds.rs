use super::{Category, Migrator};
pub struct Worlds;
impl Migrator for Worlds {
    fn id(&self) -> Category {
        Category::Worlds
    }
}
