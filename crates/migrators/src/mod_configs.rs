use super::{Category, Migrator};
pub struct ModConfigs;
impl Migrator for ModConfigs {
    fn id(&self) -> Category {
        Category::ModConfigs
    }
}
