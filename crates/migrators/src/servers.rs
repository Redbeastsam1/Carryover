use super::*;
pub struct Servers;
impl Migrator for Servers {
    fn id(&self) -> Category {
        Category::Servers
    }
    fn paths(&self, _dir: &Dir) -> io::Result<Vec<PathBuf>> {
        Ok(vec!["servers.dat".into()])
    }
}
