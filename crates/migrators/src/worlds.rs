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
        version_warning(
            self.id(),
            entry_name(path, "saves"),
            read_version(dir, path),
            target,
        )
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

pub(crate) fn read_bounded_nbt(dir: &Dir, file: &Path) -> Option<Vec<u8>> {
    const LIMIT: u64 = 16 * 1024 * 1024;
    let m = metadata(dir, file).ok()??;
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
    bounded_level(&bytes)?;
    Some(bytes)
}

fn read_version_named(dir: &Dir, path: &Path) -> Option<(Option<String>, i32)> {
    let bytes = read_bounded_nbt(dir, &path.join("level.dat"))?;
    let level: Level = fastnbt::from_bytes(&bytes).ok()?;
    let n = level.data.data_version;
    if n < 0 {
        return None;
    }
    Some((level.data.version.and_then(|v| v.name), n))
}

fn read_version(dir: &Dir, path: &Path) -> Option<McVersion> {
    let (name, n) = read_version_named(dir, path)?;
    Some(McVersion {
        release: name.unwrap_or_else(|| format!("DataVersion {n}")),
        data_version: Some(n),
    })
}

/// Collect a `Data.Version.Name -> DataVersion` map from worlds in `instances`.
/// Conflicting mappings across worlds are omitted so callers never guess.
pub fn collect_world_data_versions(
    instances: &[Instance],
) -> std::collections::HashMap<String, i32> {
    use std::collections::{HashMap, HashSet};
    let mut found: HashMap<String, i32> = HashMap::new();
    let mut conflicts: HashSet<String> = HashSet::new();
    for instance in instances {
        let Ok(dir) = directory(instance) else {
            continue;
        };
        let Ok(worlds) = Worlds.paths(&dir) else {
            continue;
        };
        for world in worlds {
            let Some((Some(name), version)) = read_version_named(&dir, &world) else {
                continue;
            };
            if conflicts.contains(&name) {
                continue;
            }
            if let Some(&existing) = found.get(&name) {
                if existing != version {
                    found.remove(&name);
                    conflicts.insert(name);
                }
            } else {
                found.insert(name, version);
            }
        }
    }
    found
}

// fastnbt recursively skips unrequested compounds. Check the shape first so
// malformed lists or pathological nesting become compatibility warnings.
fn bounded_level(mut bytes: &[u8]) -> Option<()> {
    use fastnbt::Tag;
    fn tag(input: &mut &[u8]) -> Option<Tag> {
        Tag::try_from(*input.split_off_first()?).ok()
    }
    fn count(input: &mut &[u8]) -> Option<usize> {
        let len = i32::from_be_bytes(input.split_off(..4)?.try_into().ok()?);
        usize::try_from(len).ok()
    }
    fn string(input: &mut &[u8]) -> Option<()> {
        let len = u16::from_be_bytes(input.split_off(..2)?.try_into().ok()?);
        input.split_off(..usize::from(len))?;
        Some(())
    }
    fn value(input: &mut &[u8], kind: Tag, depth: u8) -> Option<()> {
        if depth > 64 {
            return None;
        }
        let len = match kind {
            Tag::End => return None,
            Tag::Byte => 1,
            Tag::Short => 2,
            Tag::Int | Tag::Float => 4,
            Tag::Long | Tag::Double => 8,
            Tag::ByteArray => count(input)?,
            Tag::IntArray => count(input)?.checked_mul(4)?,
            Tag::LongArray => count(input)?.checked_mul(8)?,
            Tag::String => return string(input),
            Tag::Compound => loop {
                let child = tag(input)?;
                if child == Tag::End {
                    return Some(());
                }
                string(input)?;
                value(input, child, depth + 1)?;
            },
            Tag::List => {
                let element = tag(input)?;
                let n = count(input)?;
                if n > input.len() {
                    return None;
                }
                for _ in 0..n {
                    value(input, element, depth + 1)?
                }
                return Some(());
            }
        };
        input.split_off(..len)?;
        Some(())
    }
    if tag(&mut bytes)? != Tag::Compound {
        return None;
    }
    string(&mut bytes)?;
    value(&mut bytes, Tag::Compound, 0)?;
    bytes.is_empty().then_some(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reject_excessive_nesting_and_nonempty_end_lists() {
        assert!(bounded_level(&[10, 0, 0].repeat(10000)).is_none());
        assert!(bounded_level(&[10, 0, 0, 9, 0, 0, 0, 0, 0, 0, 1, 0]).is_none());
    }
}
