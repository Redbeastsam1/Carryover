use super::*;
pub struct ShaderPacks;
impl Migrator for ShaderPacks {
    fn id(&self) -> Category {
        Category::ShaderPacks
    }
    fn paths(&self, dir: &Dir) -> io::Result<Vec<PathBuf>> {
        let mut packs = children(dir, "shaderpacks")?;
        packs.extend(files(
            dir,
            &[
                "optionsshaders.txt",
                "config/iris.properties",
                "config/oculus.properties",
            ],
        )?);
        Ok(packs)
    }
}
