use super::{Category, Migrator};
pub struct Schematics;
impl Migrator for Schematics {
    fn id(&self) -> Category {
        Category::Schematics
    }
}
