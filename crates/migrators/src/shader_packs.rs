use super::*;
pub struct ShaderPacks;
impl Migrator for ShaderPacks {
    fn id(&self) -> Category {
        Category::ShaderPacks
    }
    fn paths(&self, dir: &Dir) -> io::Result<Vec<PathBuf>> {
        let mut packs = children(dir, "shaderpacks")?;
        packs.push("optionsshaders.txt".into());
        packs.push("config/iris.properties".into());
        packs.push("config/oculus.properties".into());
        Ok(packs)
    }
}
