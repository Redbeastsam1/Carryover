use super::*;
pub struct Worlds;
impl Migrator for Worlds {
    fn id(&self) -> Category {
        Category::Worlds
    }
    fn paths(&self, dir: &Dir) -> io::Result<Vec<PathBuf>> {
        let mut worlds = vec![];
        for path in children(dir, "saves")? {
            if metadata(dir, &path)?.is_some_and(|m| m.is_dir()) {
                worlds.push(path);
            }
        }
        Ok(worlds)
    }
    fn warning(&self, dir: &Dir, path: &Path, target: &McVersion) -> Option<Warning> {
        version_warning(self.id(), read_version(dir, path), target)
    }
}

use flate2::read::GzDecoder;
use serde::Deserialize;
use std::io::Read;

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Level {
    data: World,
}
#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct World {
    data_version: i32,
    version: Option<Version>,
}
#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Version {
    name: Option<String>,
}

fn read_version(dir: &Dir, path: &Path) -> Option<McVersion> {
    const LIMIT: u64 = 16 * 1024 * 1024;
    let file = path.join("level.dat");
    let m = metadata(dir, &file).ok()??;
    if !m.is_file() || m.len() > LIMIT {
        return None;
    }
    let mut bytes = vec![];
    GzDecoder::new(dir.open(file).ok()?)
        .take(LIMIT + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > LIMIT {
        return None;
    }
    let level: Level = fastnbt::from_bytes(&bytes).ok()?;
    let n = level.data.data_version;
    if n < 0 {
        return None;
    }
    Some(McVersion {
        release: level
            .data
            .version
            .and_then(|v| v.name)
            .unwrap_or_else(|| format!("DataVersion {n}")),
        data_version: Some(n),
    })
}
