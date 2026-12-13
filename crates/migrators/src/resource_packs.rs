use super::*;
pub struct ResourcePacks;
impl Migrator for ResourcePacks {
    fn id(&self) -> Category {
        Category::ResourcePacks
    }
    fn paths(&self, dir: &Dir) -> io::Result<Vec<PathBuf>> {
        children(dir, "resourcepacks")
    }
}
