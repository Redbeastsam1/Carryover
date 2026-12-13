use super::*;
pub struct ModConfigs;
impl Migrator for ModConfigs {
    fn id(&self) -> Category {
        Category::ModConfigs
    }
    fn paths(&self, dir: &Dir) -> io::Result<Vec<PathBuf>> {
        children(dir, "config")
    }
}
