use super::*;
use std::collections::{BTreeMap, HashSet};

const MULTIPLAYER_PREFIX: &str = "Multiplayer_";
const DATA_DIRS: [&str; 4] = [
    "xaero/minimap",
    "xaero/world-map",
    "XaeroWaypoints",
    "XaeroWorldMap",
];
const CONFIG_DIR: &str = "config/xaero";
const CONFIG_FILES: [&str; 4] = [
    "config/xaerohud.txt",
    "config/xaerominimap.txt",
    "config/xaeroworldmap.txt",
    "config/xaeropatreon.txt",
];

pub struct Xaero;

impl Migrator for Xaero {
    fn id(&self) -> Category {
        Category::Xaero
    }

    fn paths(&self, dir: &Dir) -> io::Result<Vec<PathBuf>> {
        let mut out = Vec::new();
        for parent in DATA_DIRS {
            out.extend(phase_two_children(dir, parent)?);
        }
        // Preserve any extra entries under xaero/ (besides minimap and world-map handled per-entry above).
        for path in phase_two_children(dir, "xaero")? {
            if path != Path::new("xaero/minimap") && path != Path::new("xaero/world-map") {
                out.push(path);
            }
        }
        if entry_metadata(dir, Path::new(CONFIG_DIR), true)?.is_some_and(|m| m.is_dir()) {
            out.push(PathBuf::from(CONFIG_DIR));
        }
        out.extend(phase_two_files(dir, &CONFIG_FILES)?);
        Ok(out)
    }

    fn plan(
        &self,
        source: &Instance,
        target: &Instance,
        request: &PlanRequest,
    ) -> Result<Plan, EngineError> {
        validate_remap_table(&request.server_remap)?;
        let dir = directory(source)?;
        let dst = match request.to {
            Destination::Existing(_) => Some(directory(target)?),
            Destination::NewInstance { .. } => None,
        };
        let mut seen_old = HashSet::new();
        let mut plan = Plan {
            request: request.clone(),
            actions: vec![],
            warnings: vec![],
            fingerprint: String::new(),
        };

        for parent in DATA_DIRS {
            let entries = phase_two_children(&dir, parent).map_err(error)?;
            let mut occupied_targets = HashSet::new();
            for path in &entries {
                let Some(key) = path.file_name().and_then(|s| s.to_str()) else {
                    continue;
                };
                let target_key = request
                    .server_remap
                    .get(key)
                    .map(String::as_str)
                    .unwrap_or(key);
                if !occupied_targets.insert(portable_key(target_key)) {
                    return Err(error(format!(
                        "Xaero destination key '{target_key}' in {parent} collides with another entry"
                    )));
                }
            }
            for path in entries {
                let Some(key) = path.file_name().and_then(|s| s.to_str()) else {
                    return Err(EngineError::InvalidPlan);
                };
                if request.server_remap.contains_key(key) {
                    seen_old.insert(key.to_owned());
                }
                let destination = if let Some(new_key) = request.server_remap.get(key) {
                    Path::new(parent).join(new_key)
                } else {
                    path.clone()
                };
                push_action(&dir, dst.as_ref(), request, path, destination, &mut plan)?;
            }
        }

        for old_key in request.server_remap.keys() {
            if !seen_old.contains(old_key) {
                return Err(error(format!(
                    "Xaero remap key '{old_key}' does not exist in source instance"
                )));
            }
        }

        for path in phase_two_children(&dir, "xaero").map_err(error)? {
            if path != Path::new("xaero/minimap") && path != Path::new("xaero/world-map") {
                push_action(&dir, dst.as_ref(), request, path.clone(), path, &mut plan)?;
            }
        }
        if entry_metadata(&dir, Path::new(CONFIG_DIR), true)
            .map_err(error)?
            .is_some_and(|m| m.is_dir())
        {
            let p = PathBuf::from(CONFIG_DIR);
            push_action(&dir, dst.as_ref(), request, p.clone(), p, &mut plan)?;
        }
        for path in phase_two_files(&dir, &CONFIG_FILES).map_err(error)? {
            push_action(&dir, dst.as_ref(), request, path.clone(), path, &mut plan)?;
        }
        Ok(plan)
    }
}

fn validate_remap_table(remap: &BTreeMap<String, String>) -> Result<(), EngineError> {
    let mut targets = HashSet::new();
    for (old_key, new_key) in remap {
        for (label, key) in [("source", old_key), ("target", new_key)] {
            if !key
                .strip_prefix(MULTIPLAYER_PREFIX)
                .is_some_and(|rest| !rest.is_empty())
            {
                return Err(error(format!(
                    "invalid Xaero {label} key '{key}': only {MULTIPLAYER_PREFIX}<address> keys can be remapped"
                )));
            }
            if !portable_component(key) {
                return Err(error(format!(
                    "invalid Xaero {label} key '{key}': must be a single portable folder name"
                )));
            }
        }
        if !targets.insert(portable_key(new_key)) {
            return Err(error(format!(
                "duplicate Xaero remap target key '{new_key}'"
            )));
        }
    }
    Ok(())
}

fn push_action(
    dir: &Dir,
    dst: Option<&Dir>,
    request: &PlanRequest,
    source: PathBuf,
    destination: PathBuf,
    plan: &mut Plan,
) -> Result<(), EngineError> {
    let measure = measure(dir, &source, true).map_err(error)?;
    if measure.entries == 0 {
        return Ok(());
    }
    let id = format!(
        "{:?}:{}",
        Category::Xaero,
        source.to_str().ok_or(EngineError::InvalidPlan)?
    );
    let existing = match dst {
        Some(d) => metadata(d, &destination).map_err(error)?.is_some(),
        None => false,
    };
    let remapped = source != destination;
    let kind = if existing {
        plan.warnings.push(Warning::DestinationExists {
            action_id: id.clone(),
        });
        match request.conflict_policy {
            ConflictPolicy::Overwrite => ActionKind::Overwrite,
            ConflictPolicy::Skip => ActionKind::Skip,
            ConflictPolicy::KeepBoth => ActionKind::CopyAs,
        }
    } else if remapped && dst.is_some() {
        ActionKind::CopyAs
    } else {
        ActionKind::Copy
    };
    plan.actions.push(Action {
        id,
        selected: kind != ActionKind::Skip,
        kind,
        source,
        destination,
        category: Category::Xaero,
        size_bytes: measure.bytes,
    });
    Ok(())
}
