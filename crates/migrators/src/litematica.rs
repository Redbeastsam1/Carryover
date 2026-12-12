use super::{Category, Migrator};
pub struct Litematica;
impl Migrator for Litematica {
    fn id(&self) -> Category {
        Category::Litematica
    }
}
