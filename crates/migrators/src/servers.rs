use super::*;
pub struct Servers;
impl Migrator for Servers {
    fn id(&self) -> Category {
        Category::Servers
    }
    fn paths(&self, dir: &Dir) -> io::Result<Vec<PathBuf>> {
        files(dir, &["servers.dat"])
    }
}
