use super::*;
pub struct Options;
impl Migrator for Options {
    fn id(&self) -> Category {
        Category::Options
    }
    fn paths(&self, dir: &Dir) -> io::Result<Vec<PathBuf>> {
        files(dir, &["options.txt"])
    }
    fn warning(&self, dir: &Dir, path: &Path, target: &McVersion) -> Option<Warning> {
        version_warning(
            self.id(),
            entry_name(path, ""),
            read_version(dir, path),
            target,
        )
    }
}

fn read_version(dir: &Dir, path: &Path) -> Option<McVersion> {
    if metadata(dir, path).ok()??.len() > 1024 * 1024 {
        return None;
    }
    let text = dir.read_to_string(path).ok()?;
    let n: i32 = text
        .lines()
        .find_map(|l| l.strip_prefix("version:"))?
        .trim()
        .parse()
        .ok()?;
    (n >= 0).then(|| McVersion {
        release: format!("DataVersion {n}"),
        data_version: Some(n),
    })
}
