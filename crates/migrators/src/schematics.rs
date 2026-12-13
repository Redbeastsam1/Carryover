use super::*;
use serde::Deserialize;

pub struct Schematics;

impl Migrator for Schematics {
    fn id(&self) -> Category {
        Category::Schematics
    }

    fn paths(&self, dir: &Dir) -> io::Result<Vec<PathBuf>> {
        children(dir, "schematics")
    }

    fn warnings(&self, dir: &Dir, path: &Path, target: &McVersion) -> Vec<Warning> {
        let Some(target_dv) = target.data_version else {
            return vec![];
        };
        let mut out = Vec::new();
        let mut stack = vec![path.to_owned()];
        while let Some(current) = stack.pop() {
            let Ok(Some(meta)) = metadata(dir, &current) else {
                continue;
            };
            if meta.is_dir() {
                if let Ok(entries) = dir.read_dir(&current) {
                    let mut child_paths: Vec<_> = entries
                        .flatten()
                        .map(|e| current.join(e.file_name()))
                        .collect();
                    child_paths.sort();
                    // Push in reverse so sorted order pops first.
                    for child in child_paths.into_iter().rev() {
                        stack.push(child);
                    }
                }
            } else if meta.is_file() && is_schematic_file(&current) {
                if let Some(dv) = read_data_version(dir, &current) {
                    if dv > target_dv {
                        out.push(Warning::ReviewCompatibility {
                            category: Category::Schematics,
                            entry: entry_name(&current, "schematics"),
                        });
                    }
                }
            }
        }
        out
    }
}

fn is_schematic_file(path: &Path) -> bool {
    path.extension()
        .and_then(|s| s.to_str())
        .is_some_and(|ext| {
            ext.eq_ignore_ascii_case("litematic")
                || ext.eq_ignore_ascii_case("schem")
                || ext.eq_ignore_ascii_case("schematic")
        })
}

#[derive(Deserialize)]
struct SchematicHeader {
    #[serde(rename = "MinecraftDataVersion")]
    minecraft_data_version: Option<i32>,
    #[serde(rename = "DataVersion")]
    data_version: Option<i32>,
    #[serde(rename = "Schematic")]
    schematic: Option<SpongeV3Header>,
}

#[derive(Deserialize)]
struct SpongeV3Header {
    #[serde(rename = "DataVersion")]
    data_version: Option<i32>,
}

fn read_data_version(dir: &Dir, file: &Path) -> Option<i32> {
    let bytes = worlds::read_bounded_nbt(dir, file)?;
    let header: SchematicHeader = fastnbt::from_bytes(&bytes).ok()?;
    let ext = file.extension()?.to_str()?;
    let dv = if ext.eq_ignore_ascii_case("litematic") {
        header.minecraft_data_version
    } else if ext.eq_ignore_ascii_case("schem") {
        header
            .data_version
            .or_else(|| header.schematic.and_then(|s| s.data_version))
    } else {
        header.data_version
    }?;
    (dv >= 0).then_some(dv)
}
