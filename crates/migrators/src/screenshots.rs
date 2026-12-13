use super::*;
pub struct Screenshots;
impl Migrator for Screenshots {
    fn id(&self) -> Category {
        Category::Screenshots
    }
    fn paths(&self, dir: &Dir) -> io::Result<Vec<PathBuf>> {
        children(dir, "screenshots")
    }
}
