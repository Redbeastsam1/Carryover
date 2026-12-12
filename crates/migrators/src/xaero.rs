use super::{Category, Migrator};
pub struct Xaero;
impl Migrator for Xaero {
    fn id(&self) -> Category {
        Category::Xaero
    }
}
