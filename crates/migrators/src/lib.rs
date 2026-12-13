//! Read-only detection and planning. All publication goes through backup::Store.
use cap_std::fs::{Dir, Metadata};
use carryover_types::*;
use std::{
    io,
    path::{Path, PathBuf},
};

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
    let mut part = PathBuf::new();
    for c in path.components() {
        part.push(c);
        let m = match dir.symlink_metadata(&part) {
            Ok(m) => m,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        #[cfg(windows)]
        {
            use cap_std::fs::MetadataExt;
            if m.file_attributes() & 0x400 != 0 {
                return Ok(None);
            }
        }
        if m.file_type().is_symlink() {
            return Ok(None);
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

fn measure(dir: &Dir, path: &Path) -> io::Result<Detection> {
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
            let entry = measure(&dir, &path).map_err(error)?;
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
        for path in self.paths(&dir).map_err(error)? {
            let measure = measure(&dir, &path).map_err(error)?;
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
            if let Some(w) = self.warning(
                &dir,
                &path,
                request.target_version.as_ref().unwrap_or(&target.version),
            ) {
                plan.warnings.push(w);
            }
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

fn version_warning(
    category: Category,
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
        _ => Some(Warning::ReviewCompatibility { category }),
    }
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
