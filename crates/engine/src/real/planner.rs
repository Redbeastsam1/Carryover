use super::*;
use std::collections::HashSet;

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
    let installed = tokio::task::spawn_blocking(move || scan(&source.root, source.loader))
        .await
        .map_err(failed)?
        .map_err(failed)?;
    let (mut rows, latest) = client
        .with_hashes(installed.hashes.clone())
        .updates_with_versions(&target, &installed.rows)
        .await?;
    rows.extend(installed.unreadable.into_iter().map(|(_, r)| r));
    let instances = instances.to_vec();
    tokio::task::spawn_blocking(move || {
        let destination_mods = if !inplace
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
