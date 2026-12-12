use super::{Category, Migrator};
pub struct Options;
impl Migrator for Options {
    fn id(&self) -> Category {
        Category::Options
    }
}
