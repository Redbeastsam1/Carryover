//! Read-only detection and planning. All publication goes through backup::Store.
use cap_std::fs::{Dir, Metadata};
use carryover_types::*;
use std::{
    io,
    path::{Path, PathBuf},
};
use unicode_normalization::UnicodeNormalization;

#[derive(Default, Debug, PartialEq, Eq)]
pub struct Detection {
    pub entries: u64,
    pub files: u64,
    pub bytes: u64,
}

fn error(e: impl std::fmt::Display) -> EngineError {
    EngineError::Failed(e.to_string())
}

fn directory(i: &Instance) -> Result<Dir, EngineError> {
    if !i.root.is_absolute() || !i.root.symlink_metadata().map_err(error)?.is_dir() {
        return Err(EngineError::InvalidPlan);
    }
    Dir::open_ambient_dir(&i.root, cap_std::ambient_authority()).map_err(error)
}

fn metadata(dir: &Dir, path: &Path) -> io::Result<Option<Metadata>> {
    entry_metadata(dir, path, false)
}

// Reject a link at an action root or above it. Nested links inside a
// directory action are skipped and reported by the executor.
fn entry_metadata(dir: &Dir, path: &Path, reject_links: bool) -> io::Result<Option<Metadata>> {
    let mut part = PathBuf::new();
    for c in path.components() {
        part.push(c);
        let m = match dir.symlink_metadata(&part) {
            Ok(m) => m,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        if is_link(&m) {
            return if reject_links {
                Err(io::Error::other(format!("link at {}", part.display())))
            } else {
                Ok(None)
            };
        }
        if part == path {
            return Ok(Some(m));
        }
        if !m.is_dir() {
            return Ok(None);
        }
    }
    Ok(None)
}

fn is_link(m: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use cap_std::fs::MetadataExt;
        if m.file_attributes() & 0x400 != 0 {
            return true;
        }
    }
    m.file_type().is_symlink()
}

fn phase_two_children(dir: &Dir, parent: &str) -> io::Result<Vec<PathBuf>> {
    entry_metadata(dir, Path::new(parent), true)?;
    children(dir, parent)
}

fn phase_two_files(dir: &Dir, names: &[&str]) -> io::Result<Vec<PathBuf>> {
    for name in names {
        entry_metadata(dir, Path::new(name), true)?;
    }
    files(dir, names)
}

fn files(dir: &Dir, names: &[&str]) -> io::Result<Vec<PathBuf>> {
    let mut result = vec![];
    for name in names {
        if metadata(dir, Path::new(name))?.is_some_and(|m| m.is_file()) {
            result.push(PathBuf::from(name));
        }
    }
    Ok(result)
}

fn children(dir: &Dir, parent: &str) -> io::Result<Vec<PathBuf>> {
    if !metadata(dir, Path::new(parent))?.is_some_and(|m| m.is_dir()) {
        return Ok(vec![]);
    }
    let mut paths = dir
        .read_dir(parent)?
        .map(|entry| entry.map(|e| Path::new(parent).join(e.file_name())))
        .collect::<io::Result<Vec<_>>>()?;
    paths.sort();
    Ok(paths)
}

fn measure(dir: &Dir, path: &Path, strict_names: bool) -> io::Result<Detection> {
    if strict_names {
        entry_metadata(dir, path, true)?;
    }
    let mut out = Detection::default();
    let mut stack = vec![path.to_owned()];
    while let Some(p) = stack.pop() {
        if p.file_name()
            .is_some_and(|name| name.eq_ignore_ascii_case("session.lock"))
        {
            continue;
        }
        let Some(m) = metadata(dir, &p)? else {
            continue;
        };
        if strict_names
            && !p
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(portable_component)
        {
            return Err(io::Error::other(format!(
                "unsafe file name at {}",
                p.display()
            )));
        }
        if p == path {
            out.entries = 1
        }
        if m.is_dir() {
            for entry in dir.read_dir(&p)? {
                stack.push(p.join(entry?.file_name()));
            }
        } else if m.is_file() {
            out.files += 1;
            out.bytes = out
                .bytes
                .checked_add(m.len())
                .ok_or_else(|| io::Error::other("size overflow"))?;
        } else {
            return Err(io::Error::other("unsupported file type"));
        }
    }
    Ok(out)
}

pub trait Migrator: Send + Sync {
    fn id(&self) -> Category;
    fn paths(&self, _dir: &Dir) -> io::Result<Vec<PathBuf>> {
        Ok(vec![])
    }
    fn detect(&self, source: &Instance) -> Result<Detection, EngineError> {
        let dir = directory(source)?;
        let mut total = Detection::default();
        for path in self.paths(&dir).map_err(error)? {
            let entry = measure(&dir, &path, false).map_err(error)?;
            total.entries += entry.entries;
            total.files += entry.files;
            total.bytes = total
                .bytes
                .checked_add(entry.bytes)
                .ok_or(EngineError::InvalidPlan)?;
        }
        Ok(total)
    }
    fn warning(&self, _dir: &Dir, _path: &Path, _target: &McVersion) -> Option<Warning> {
        None
    }
    fn warnings(&self, dir: &Dir, path: &Path, target: &McVersion) -> Vec<Warning> {
        self.warning(dir, path, target).into_iter().collect()
    }
    fn plan(
        &self,
        source: &Instance,
        target: &Instance,
        request: &PlanRequest,
    ) -> Result<Plan, EngineError> {
        let dir = directory(source)?;
        let dst = match request.to {
            Destination::Existing(_) => Some(directory(target)?),
            Destination::NewInstance { .. } => None,
        };
        let category = self.id();
        let mut plan = Plan {
            request: request.clone(),
            actions: vec![],
            warnings: vec![],
            fingerprint: String::new(),
        };
        let strict_names = matches!(category, Category::Litematica | Category::Schematics);
        let version = request
            .target_version
            .as_ref()
            .filter(|v| v.data_version.is_some() || v.release != target.version.release)
            .unwrap_or(&target.version);
        for path in self.paths(&dir).map_err(error)? {
            let measure = measure(&dir, &path, strict_names).map_err(error)?;
            if measure.entries == 0 {
                continue;
            }
            let id = format!(
                "{category:?}:{}",
                path.to_str().ok_or(EngineError::InvalidPlan)?
            );
            let existing = match &dst {
                Some(d) => metadata(d, &path).map_err(error)?.is_some(),
                None => false,
            };
            let kind = if existing {
                plan.warnings.push(Warning::DestinationExists {
                    action_id: id.clone(),
                });
                match request.conflict_policy {
                    ConflictPolicy::Overwrite => ActionKind::Overwrite,
                    ConflictPolicy::Skip => ActionKind::Skip,
                    ConflictPolicy::KeepBoth => ActionKind::CopyAs,
                }
            } else {
                ActionKind::Copy
            };
            plan.warnings.extend(self.warnings(&dir, &path, version));
            plan.actions.push(Action {
                id,
                selected: kind != ActionKind::Skip,
                kind,
                source: path.clone(),
                destination: path,
                category,
                size_bytes: measure.bytes,
            });
        }
        Ok(plan)
    }
    fn apply(&self, _action: &Action) -> Result<(), EngineError> {
        Err(error("use Execute for backup-first publication"))
    }
}

fn entry_name(path: &Path, prefix: &str) -> Option<String> {
    let rel = if prefix.is_empty() {
        path
    } else {
        path.strip_prefix(prefix).unwrap_or(path)
    };
    let mut parts = Vec::new();
    for part in rel.components() {
        if let std::path::Component::Normal(s) = part {
            parts.push(s.to_str()?);
        }
    }
    (!parts.is_empty()).then(|| parts.join("/"))
}

pub(crate) fn portable_component(name: &str) -> bool {
    if name.is_empty() || name.len() > 255 {
        return false;
    }
    let mut parts = Path::new(name).components();
    if !matches!(parts.next(), Some(std::path::Component::Normal(_))) || parts.next().is_some() {
        return false;
    }
    let upper = portable_key(name);
    let stem = upper.split('.').next().unwrap_or_default().trim_end();
    let device = matches!(stem, "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$")
        || ["COM", "LPT"].iter().any(|prefix| {
            stem.strip_prefix(prefix)
                .is_some_and(|n| n.len() == 1 && n.as_bytes()[0].is_ascii_digit())
        });
    !device
        && !upper.contains("..")
        && !upper.ends_with([' ', '.'])
        && !upper.contains(['/', '\\', ':', '<', '>', '"', '|', '?', '*'])
        && !upper.chars().any(char::is_control)
}

fn portable_key(name: &str) -> String {
    name.nfkc().flat_map(char::to_uppercase).collect()
}

fn version_warning(
    category: Category,
    entry: Option<String>,
    version: Option<McVersion>,
    target: &McVersion,
) -> Option<Warning> {
    match (version, target.data_version) {
        (Some(from), Some(to)) if from.data_version.is_some_and(|v| v > to) => {
            Some(Warning::Downgrade {
                from,
                to: target.clone(),
            })
        }
        (Some(_), Some(_)) => None,
        _ => Some(Warning::ReviewCompatibility { category, entry }),
    }
}

/// Detect all non-empty migration categories in `source`, omitting categories with nothing found.
pub fn detect_all(source: &Instance) -> Result<Vec<DetectedCategory>, EngineError> {
    let mut found = Vec::new();
    for migrator in REGISTRY {
        let d = migrator.detect(source)?;
        if d.entries > 0 {
            found.push(DetectedCategory {
                category: migrator.id(),
                entries: d.entries,
                files: d.files,
                bytes: d.bytes,
            });
        }
    }
    let dir = directory(source)?;
    let mut mods = Detection::default();
    for path in children(&dir, "mods").map_err(error)? {
        let is_jar = path
            .extension()
            .and_then(|s| s.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("jar"));
        if !is_jar {
            continue;
        }
        if let Some(m) = metadata(&dir, &path).map_err(error)? {
            if m.is_file() {
                mods.entries += 1;
                mods.files += 1;
                mods.bytes = mods
                    .bytes
                    .checked_add(m.len())
                    .ok_or(EngineError::InvalidPlan)?;
            }
        }
    }
    if mods.entries > 0 {
        found.push(DetectedCategory {
            category: Category::Mods,
            entries: mods.entries,
            files: mods.files,
            bytes: mods.bytes,
        });
    }
    Ok(found)
}

pub mod litematica;
pub mod mod_configs;
pub mod options;
pub mod resource_packs;
pub mod schematics;
pub mod screenshots;
pub mod servers;
pub mod shader_packs;
pub mod worlds;
pub mod xaero;

pub static REGISTRY: &[&dyn Migrator] = &[
    &worlds::Worlds,
    &servers::Servers,
    &options::Options,
    &mod_configs::ModConfigs,
    &resource_packs::ResourcePacks,
    &shader_packs::ShaderPacks,
    &xaero::Xaero,
    &litematica::Litematica,
    &schematics::Schematics,
    &screenshots::Screenshots,
];

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::{write::GzEncoder, Compression};
    use serde::Serialize;
    use std::{fs, io::Write};

    #[derive(Serialize)]
    #[serde(rename_all = "PascalCase")]
    struct TestLevel {
        data: TestWorld,
    }
    #[derive(Serialize)]
    #[serde(rename_all = "PascalCase")]
    struct TestWorld {
        data_version: i32,
        version: TestVersion,
    }
    #[derive(Serialize)]
    #[serde(rename_all = "PascalCase")]
    struct TestVersion {
        name: String,
    }

    fn write_level(path: &Path, name: &str, data_version: i32) {
        let raw = fastnbt::to_bytes(&TestLevel {
            data: TestWorld {
                data_version,
                version: TestVersion { name: name.into() },
            },
        })
        .unwrap();
        let mut gz = GzEncoder::new(Vec::new(), Compression::default());
        gz.write_all(&raw).unwrap();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, gz.finish().unwrap()).unwrap();
    }

    fn instance_at(id: &str, root: &Path) -> Instance {
        Instance {
            id: id.into(),
            name: id.into(),
            root: root.to_owned(),
            launcher: Launcher::Folder,
            loader: Loader::Fabric,
            version: McVersion {
                release: "1.21.4".into(),
                data_version: Some(4189),
            },
        }
    }

    #[test]
    fn detect_all_reports_nonempty_categories_and_omits_empty() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        write_level(&root.join("saves/Meadow/level.dat"), "1.21.4", 4189);
        fs::write(root.join("saves/Meadow/session.lock"), b"lock").unwrap();
        fs::create_dir_all(root.join("mods")).unwrap();
        fs::write(root.join("mods/a.jar"), b"12345").unwrap();
        fs::write(root.join("mods/b.jar.disabled"), b"ignored").unwrap();

        let detected = detect_all(&instance_at("src", root)).unwrap();
        assert_eq!(detected.len(), 2);
        assert_eq!(detected[0].category, Category::Worlds);
        assert_eq!(detected[0].entries, 1);
        assert_eq!(detected[0].files, 1);
        assert!(detected[0].bytes > 0);
        assert_eq!(
            detected[1],
            DetectedCategory {
                category: Category::Mods,
                entries: 1,
                files: 1,
                bytes: 5,
            }
        );
    }

    #[test]
    fn world_warning_populates_folder_name_and_collect_maps_consistent_versions() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a");
        let b = dir.path().join("b");
        write_level(&a.join("saves/First/level.dat"), "1.21.4", 4189);
        write_level(&a.join("saves/Disagree/level.dat"), "26.4", 5136);
        write_level(&b.join("saves/Other/level.dat"), "26.4", 9999);
        fs::create_dir_all(a.join("saves/Broken")).unwrap();
        fs::write(a.join("saves/Broken/level.dat"), b"not-gzip").unwrap();

        let cap = Dir::open_ambient_dir(&a, cap_std::ambient_authority()).unwrap();
        let warning = worlds::Worlds.warning(
            &cap,
            Path::new("saves/Broken"),
            &McVersion {
                release: "1.21.4".into(),
                data_version: Some(4189),
            },
        );
        assert_eq!(
            warning,
            Some(Warning::ReviewCompatibility {
                category: Category::Worlds,
                entry: Some("Broken".into()),
            })
        );

        let collected =
            worlds::collect_world_data_versions(&[instance_at("a", &a), instance_at("b", &b)]);
        assert_eq!(collected.get("1.21.4"), Some(&4189));
        assert_eq!(collected.get("26.4"), None);
    }

    fn write_nbt(path: &Path, raw: &[u8]) {
        let mut gz = GzEncoder::new(Vec::new(), Compression::default());
        gz.write_all(raw).unwrap();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, gz.finish().unwrap()).unwrap();
    }

    #[test]
    fn phase2_migrators_detect_and_check_schematic_headers_and_xaero_remaps() {
        use std::collections::BTreeMap;
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        let dst = dir.path().join("dst");
        fs::create_dir_all(&dst).unwrap();

        fs::create_dir_all(src.join("xaero/minimap/Multiplayer_old.example.com_25565")).unwrap();
        fs::write(
            src.join("xaero/minimap/Multiplayer_old.example.com_25565/waypoints.txt"),
            b"wp",
        )
        .unwrap();
        fs::create_dir_all(src.join("xaero/world-map/SingleWorld")).unwrap();
        fs::write(src.join("xaero/world-map/SingleWorld/map.zip"), b"map").unwrap();
        fs::create_dir_all(src.join("XaeroWaypoints_BACKUP240807/old")).unwrap();
        fs::write(src.join("XaeroWaypoints_BACKUP240807/old/a.txt"), b"bak").unwrap();
        fs::create_dir_all(src.join("config/xaero/minimap")).unwrap();
        fs::write(src.join("config/xaero/minimap/client.cfg"), b"cfg").unwrap();

        fs::create_dir_all(src.join("config/litematica")).unwrap();
        fs::write(src.join("config/litematica/area.json"), b"{}").unwrap();
        fs::write(src.join("config/malilib.json"), b"{}").unwrap();

        #[derive(Serialize)]
        struct Litematic {
            #[serde(rename = "MinecraftDataVersion")]
            dv: i32,
        }
        #[derive(Serialize)]
        struct SpongeV3Root {
            #[serde(rename = "Schematic")]
            schematic: SpongeV3Inner,
        }
        #[derive(Serialize)]
        struct SpongeV3Inner {
            #[serde(rename = "DataVersion")]
            dv: i32,
        }
        #[derive(Serialize)]
        struct SpongeV2 {
            #[serde(rename = "DataVersion")]
            dv: i32,
        }
        #[derive(Serialize)]
        struct LegacySchematic {
            #[serde(rename = "Materials")]
            materials: String,
        }

        write_nbt(
            &src.join("schematics/NewCastle.litematic"),
            &fastnbt::to_bytes(&Litematic { dv: 5136 }).unwrap(),
        );
        write_nbt(
            &src.join("schematics/sub/V3Farm.schem"),
            &fastnbt::to_bytes(&SpongeV3Root {
                schematic: SpongeV3Inner { dv: 5136 },
            })
            .unwrap(),
        );
        write_nbt(
            &src.join("schematics/Older.schem"),
            &fastnbt::to_bytes(&SpongeV2 { dv: 3465 }).unwrap(),
        );
        write_nbt(
            &src.join("schematics/Old.schematic"),
            &fastnbt::to_bytes(&LegacySchematic {
                materials: "Alpha".into(),
            })
            .unwrap(),
        );
        fs::write(src.join("schematics/Corrupt.litematic"), b"not-nbt").unwrap();

        let src_inst = instance_at("src", &src);
        let dst_inst = instance_at("dst", &dst);
        let detected = detect_all(&src_inst).unwrap();
        let cats: Vec<_> = detected.iter().map(|d| d.category).collect();
        assert!(cats.contains(&Category::Xaero));
        assert!(cats.contains(&Category::Litematica));
        assert!(cats.contains(&Category::Schematics));
        let xaero_det = detected
            .iter()
            .find(|d| d.category == Category::Xaero)
            .unwrap();
        assert_eq!(xaero_det.files, 3);

        let req = PlanRequest {
            release_channel: Default::default(),
            mod_selection: None,
            server_remap: BTreeMap::new(),
            from: "src".into(),
            to: Destination::Existing("dst".into()),
            target_version: Some(McVersion {
                release: "1.21.4".into(),
                data_version: Some(4189),
            }),
            conflict_policy: ConflictPolicy::Overwrite,
            include: vec![Category::Schematics],
        };
        let schem_plan = schematics::Schematics
            .plan(&src_inst, &dst_inst, &req)
            .unwrap();
        assert_eq!(schem_plan.actions.len(), 5);
        assert_eq!(
            schem_plan.warnings,
            vec![
                Warning::ReviewCompatibility {
                    category: Category::Schematics,
                    entry: Some("Corrupt.litematic".into()),
                },
                Warning::ReviewCompatibility {
                    category: Category::Schematics,
                    entry: Some("NewCastle.litematic".into()),
                },
                Warning::ReviewCompatibility {
                    category: Category::Schematics,
                    entry: Some("Old.schematic".into()),
                },
                Warning::ReviewCompatibility {
                    category: Category::Schematics,
                    entry: Some("sub/V3Farm.schem".into()),
                },
            ]
        );

        let mut bad_req = req.clone();
        bad_req.include = vec![Category::Xaero];
        bad_req.server_remap = BTreeMap::from([("SingleWorld".into(), "Multiplayer_x".into())]);
        assert!(xaero::Xaero.plan(&src_inst, &dst_inst, &bad_req).is_err());

        bad_req.server_remap =
            BTreeMap::from([("Multiplayer_missing".into(), "Multiplayer_x".into())]);
        assert!(xaero::Xaero.plan(&src_inst, &dst_inst, &bad_req).is_err());

        bad_req.server_remap = BTreeMap::from([(
            "Multiplayer_old.example.com_25565".into(),
            "Multiplayer_new.example.com_25565".into(),
        )]);
        let xaero_plan = xaero::Xaero.plan(&src_inst, &dst_inst, &bad_req).unwrap();
        let remapped = xaero_plan
            .actions
            .iter()
            .find(|a| a.source == Path::new("xaero/minimap/Multiplayer_old.example.com_25565"))
            .unwrap();
        assert_eq!(remapped.kind, ActionKind::CopyAs);
        assert_eq!(
            remapped.destination,
            Path::new("xaero/minimap/Multiplayer_new.example.com_25565")
        );
    }
}
