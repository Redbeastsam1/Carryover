use super::{Category, Migrator};
pub struct Servers;
impl Migrator for Servers {
    fn id(&self) -> Category {
        Category::Servers
    }
}
