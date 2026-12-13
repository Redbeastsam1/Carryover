use super::*;

const CONFIG_DIRS: [&str; 2] = ["config/litematica", "config/malilib"];
const CONFIG_FILES: [&str; 2] = ["config/litematica.json", "config/malilib.json"];

pub struct Litematica;

impl Migrator for Litematica {
    fn id(&self) -> Category {
        Category::Litematica
    }

    fn paths(&self, dir: &Dir) -> io::Result<Vec<PathBuf>> {
        let mut out = Vec::new();
        for name in CONFIG_DIRS {
            let p = PathBuf::from(name);
            if entry_metadata(dir, &p, true)?.is_some_and(|m| m.is_dir()) {
                out.push(p);
            }
        }
        out.extend(phase_two_files(dir, &CONFIG_FILES)?);
        Ok(out)
    }
}
