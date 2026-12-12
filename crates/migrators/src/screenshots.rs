use super::{Category, Migrator};
pub struct Screenshots;
impl Migrator for Screenshots {
    fn id(&self) -> Category {
        Category::Screenshots
    }
}
