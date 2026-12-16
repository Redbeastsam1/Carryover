use super::*;
use std::collections::{HashMap, HashSet};

pub const MAX_COMPATIBILITY_WARNINGS_PER_CATEGORY: usize = 50;

fn failed(e: impl std::fmt::Display) -> EngineError {
    EngineError::Failed(e.to_string())
}

pub(super) async fn plan<H: Http>(
    instances: &[Instance],
    client: &ModrinthClient<H>,
    request: PlanRequest,
) -> Result<Plan, EngineError> {
    let find = |id: &str| {
        instances
            .iter()
            .find(|i| i.id == id && id != backup::NEW_PARENT)
            .cloned()
            .ok_or_else(|| EngineError::UnknownInstance(id.into()))
    };
    let mut request = request;
    if request.include == [Category::Mods] && request.conflict_policy == ConflictPolicy::KeepBoth {
        request.conflict_policy = ConflictPolicy::Overwrite;
    }
    if request.include.is_empty() {
        return Err(failed("select at least one migration category"));
    }
    if !request.server_remap.is_empty() && !request.include.contains(&Category::Xaero) {
        return Err(failed("server remapping requires the Xaero category"));
    }
    let mods = request.include.contains(&Category::Mods);
    let source = find(&request.from)?;
    let (mut target, inplace) = match &request.to {
        Destination::Existing(id) => (find(id)?, id == &source.id),
        Destination::NewInstance {
            name,
            version,
            loader,
            launcher,
        } => {
            if !instances.iter().any(|i| i.id == backup::NEW_PARENT) {
                return Err(failed("configure a new instance parent first"));
            }
            (
                Instance {
                    id: String::new(),
                    root: PathBuf::new(),
                    name: name.clone(),
                    version: version.clone(),
                    loader: *loader,
                    launcher: *launcher,
                },
                false,
            )
        }
    };
    if let Some(v) = &request.target_version {
        target.version = v.clone();
    }
    if target.loader == Loader::Unknown {
        target.loader = source.loader;
    }
    if inplace {
        if request.include != [Category::Mods] {
            return Err(EngineError::SameInstance);
        }
        if let Some(target_version) = &request.target_version {
            if target_version.release != source.version.release {
                return Err(failed(format!(
                    "in-place mod updates must target the instance's Minecraft version ({}, got {})",
                    source.version.release, target_version.release
                )));
            }
        }
    }
    let mut installed = Installed::default();
    let mut rows = vec![];
    let mut latest = providers::Versions::new();
    if mods {
        let input = source.clone();
        installed = tokio::task::spawn_blocking(move || {
            if backup::jar_exists(&input.root, Path::new("mods"))? {
                scan(&input.root, input.loader).map_err(failed)
            } else {
                Ok(Installed::default())
            }
        })
        .await
        .map_err(failed)??;
        if !installed.rows.is_empty() {
            (rows, latest) = client
                .with_hashes(installed.hashes.clone())
                .with_release_channel(request.release_channel)
                .updates_with_versions(&target, &installed.rows)
                .await?;
        }
        rows.extend(installed.unreadable.into_iter().map(|(_, r)| r));
    }
    let instances = instances.to_vec();
    tokio::task::spawn_blocking(move || {
        let destination_mods = if mods
            && !inplace
            && !target.root.as_os_str().is_empty()
            && backup::jar_exists(&target.root, Path::new("mods"))?
        {
            scan(&target.root, target.loader).map_err(failed)?.rows
        } else {
            vec![]
        };
        let mut plan = Plan {
            request,
            actions: vec![],
            warnings: vec![],
            fingerprint: String::new(),
        };
        let projects: HashSet<_> = rows.iter().filter_map(|r| r.project_id.clone()).collect();
        let owners: Vec<_> = rows
            .iter()
            .map(|r| (r.id.clone(), format!("mod:{}", r.file_name)))
            .collect();
        let mut seen = HashSet::new();
        let mut bound = vec![];
        for (index, row) in rows.into_iter().enumerate() {
            if plan
                .request
                .mod_selection
                .as_ref()
                .is_some_and(|selection| {
                    !selection.iter().any(|s| {
                        s.file_name == row.file_name
                            && Some(&s.project_id) == row.project_id.as_ref()
                    })
                })
                || !seen.insert(row.file_name.clone())
            {
                continue;
            }
            let local = Path::new("mods").join(&row.file_name);
            let mut action = Action {
                id: format!("mod:{}", row.file_name),
                source: local.clone(),
                destination: local.clone(),
                category: Category::Mods,
                size_bytes: 0,
                kind: ActionKind::Skip,
                selected: false,
            };
            match row.status {
                UpdateStatus::Current if inplace => continue,
                UpdateStatus::Current => {
                    action.kind = ActionKind::Copy;
                    action.size_bytes = installed.files[index]
                        .symlink_metadata()
                        .map_err(failed)?
                        .len();
                }
                UpdateStatus::Available {
                    file_name,
                    url,
                    sha512,
                    version_id,
                    ..
                } => {
                    providers::validate_url(&url)?;
                    action.destination = backup::jar_path(&file_name).map_err(failed)?;
                    let version = &latest[&installed.hashes[index]];
                    action.size_bytes = version
                        .files
                        .iter()
                        .find(|f| f.primary)
                        .ok_or(EngineError::InvalidPlan)?
                        .size;
                    action.kind = ActionKind::Download {
                        project_id: version.project_id.clone(),
                        version_id,
                        sha: sha512,
                        url,
                    };
                }
                _ => {
                    plan.warnings.push(Warning::ReviewCompatibility {
                        category: Category::Mods,
                        entry: Some(row.file_name.clone()),
                    });
                    plan.actions.push(action);
                    continue;
                }
            }
            bound.push(index);
            let download = matches!(action.kind, ActionKind::Download { .. });
            let same = inplace && local == action.destination;
            let conflict = !target.root.as_os_str().is_empty()
                && backup::jar_exists(&target.root, &action.destination)?;
            let mut older = destination_mods.iter().filter(|m| {
                m.id == row.id && Path::new("mods").join(&m.file_name) != action.destination
            });
            let old = older.next();
            if older.next().is_some() {
                return Err(failed("multiple destination jars for the same mod ID"));
            }
            if conflict || old.is_some() {
                plan.warnings.push(Warning::DestinationExists {
                    action_id: action.id.clone(),
                });
                if plan.request.conflict_policy == ConflictPolicy::Skip {
                    action.kind = ActionKind::Skip;
                    plan.actions.push(action);
                    continue;
                }
            }
            if download {
                for d in &latest[&installed.hashes[index]].dependencies {
                    if d.dependency_type == "required"
                        && !d
                            .project_id
                            .as_ref()
                            .is_some_and(|id| projects.contains(id))
                    {
                        let dependency = d
                            .project_id
                            .clone()
                            .or_else(|| d.version_id.clone())
                            .unwrap_or_else(|| "unknown".into());
                        plan.warnings.push(Warning::MissingDependency {
                            mod_name: row.name.clone(),
                            dependency,
                        });
                    }
                }
            }
            action.selected = true;
            plan.actions.push(action);
            if (inplace && download && !same) || old.is_some() {
                let local = if let Some(old) = old {
                    backup::jar_path(&old.file_name).map_err(failed)?
                } else {
                    local
                };
                plan.actions.push(Action {
                    id: format!("retire:{}", row.file_name),
                    kind: ActionKind::Delete,
                    category: Category::Mods,
                    source: PathBuf::new(),
                    destination: local,
                    size_bytes: 0,
                    selected: true,
                });
            }
        }
        let mut target = target;
        if target.version.data_version.is_none()
            && !target.version.release.is_empty()
            && target.version.release != "unknown"
        {
            let world_data = migrators::worlds::collect_world_data_versions(&instances);
            target.version.data_version =
                providers::lookup_data_version(&target.version.release, &world_data);
        }
        append_categories(&mut plan, &source, &target, &owners)?;
        plan.warnings = cap_compatibility_warnings(plan.warnings);
        plan.fingerprint = backup::fingerprint(&instances, &plan)?;
        // Reject a source that changed while the batch requests were in flight.
        // Execute independently rechecks the fingerprint made above.
        for i in bound {
            if scanner::read_jar(&installed.files[i])
                .map_err(failed)?
                .sha512
                != installed.hashes[i]
            {
                return Err(EngineError::InvalidPlan);
            }
        }
        Ok(plan)
    })
    .await
    .map_err(failed)?
}

fn append_categories(
    plan: &mut Plan,
    source: &Instance,
    target: &Instance,
    owners: &[(String, String)],
) -> Result<(), EngineError> {
    let includes = |c| plan.request.include.contains(&c);
    let selected: HashSet<_> = plan
        .actions
        .iter()
        .filter(|a| a.selected)
        .map(|a| a.id.clone())
        .collect();
    let skipped = owners.iter().any(|(_, id)| !selected.contains(id));
    let fragments = migrators::REGISTRY
        .iter()
        .filter(|m| includes(m.id()))
        .map(|m| m.plan(source, target, &plan.request))
        .collect::<Result<Vec<_>, _>>()?;
    // Dedicated migrators own their config paths when both categories are selected.
    let dedicated_configs: HashSet<_> = fragments
        .iter()
        .flat_map(|fragment| &fragment.actions)
        .filter(|a| matches!(a.category, Category::Xaero | Category::Litematica))
        .filter(|a| a.source.starts_with("config"))
        .map(|a| a.source.clone())
        .collect();
    for mut fragment in fragments {
        for mut a in fragment.actions {
            let original_id = a.id.clone();
            if a.category == Category::ModConfigs
                && (dedicated_configs.contains(&a.source)
                    || includes(Category::ShaderPacks) && shader_setting(&a.source))
            {
                fragment.warnings.retain(|w|!matches!(w,Warning::DestinationExists{action_id} if action_id==&original_id));
                continue;
            }
            let generic_config = a.category == Category::ModConfigs || shader_setting(&a.source);
            if generic_config || dedicated_configs.contains(&a.source) {
                if includes(Category::Mods) {
                    let name = a
                        .source
                        .iter()
                        .nth(1)
                        .and_then(|s| s.to_str())
                        .unwrap_or_default()
                        .to_lowercase();
                    let owner = owners
                        .iter()
                        .filter(|(id, _)| {
                            name.strip_prefix(&id.to_lowercase()).is_some_and(|tail| {
                                tail.is_empty() || tail.starts_with(['.', '-', '_'])
                            })
                        })
                        .max_by_key(|(id, _)| id.len());
                    match owner {
                        Some((_, id)) if selected.contains(id) => {
                            a.id = format!("linked/{id}/{}", a.id)
                        }
                        Some(_) => {
                            a.kind = ActionKind::Skip;
                            a.selected = false;
                        }
                        None if skipped => {
                            a.kind = ActionKind::Skip;
                            a.selected = false;
                        }
                        _ => {}
                    }
                }
                if generic_config && a.kind != ActionKind::Skip {
                    let entry = a
                        .source
                        .strip_prefix("config")
                        .unwrap_or(&a.source)
                        .to_str()
                        .map(str::to_owned);
                    plan.warnings.push(Warning::ReviewCompatibility {
                        category: Category::ModConfigs,
                        entry,
                    });
                }
            }
            if original_id != a.id {
                for warning in &mut fragment.warnings {
                    if let Warning::DestinationExists { action_id } = warning {
                        if *action_id == original_id {
                            action_id.clone_from(&a.id);
                        }
                    }
                }
            }
            plan.actions.push(a);
        }
        plan.warnings.extend(fragment.warnings);
    }
    Ok(())
}

/// Keep at most `MAX_COMPATIBILITY_WARNINGS_PER_CATEGORY` per-entry compatibility
/// warnings per category, collapsing any excess into one category-level warning (`entry: None`).
fn cap_compatibility_warnings(warnings: Vec<Warning>) -> Vec<Warning> {
    let mut counts: HashMap<Category, usize> = HashMap::new();
    let mut overflowed: HashSet<Category> = HashSet::new();
    let mut out = Vec::with_capacity(warnings.len());
    for warning in warnings {
        if let Warning::ReviewCompatibility {
            category,
            entry: Some(_),
        } = &warning
        {
            let count = counts.entry(*category).or_insert(0);
            if *count < MAX_COMPATIBILITY_WARNINGS_PER_CATEGORY {
                *count += 1;
                out.push(warning);
            } else if overflowed.insert(*category) {
                out.push(Warning::ReviewCompatibility {
                    category: *category,
                    entry: None,
                });
            }
        } else {
            out.push(warning);
        }
    }
    out
}
fn shader_setting(path: &Path) -> bool {
    path == Path::new("config/iris.properties") || path == Path::new("config/oculus.properties")
}
