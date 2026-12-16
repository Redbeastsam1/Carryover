use carryover_types::*;
use scanner::Environment;
use std::collections::{BTreeMap, BTreeSet};
use std::io;

pub(super) fn analyze(
    instance: &Instance,
    destination: AnalysisDestination,
) -> Result<AnalysisResult, EngineError> {
    let entries = match scanner::scan_mods(&instance.root.join("mods")) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => vec![],
        Err(e) => return Err(EngineError::Failed(format!("mod analysis: {e}"))),
    };
    let mut unreadable = vec![];
    let mut mods = vec![];
    let mut by_id: BTreeMap<_, BTreeSet<_>> = BTreeMap::new();
    for entry in entries {
        let name = entry
            .path
            .file_name()
            .and_then(|s| s.to_str())
            .ok_or_else(|| EngineError::Failed("mod filename is not valid UTF-8".into()))?
            .to_owned();
        match entry.result {
            Ok(jar) => {
                for m in jar.mods {
                    if instance.loader != Loader::Unknown
                        && instance.loader != m.loader
                        && !(instance.loader == Loader::Quilt && m.loader == Loader::Fabric)
                    {
                        continue;
                    }
                    by_id.entry(m.id.clone()).or_default().insert(name.clone());
                    mods.push((name.clone(), m));
                }
            }
            Err(e) => unreadable.push(UnreadableArchive {
                file_name: name,
                reason: e.to_string(),
            }),
        }
    }
    let installed: BTreeSet<_> = mods
        .iter()
        .flat_map(|(_, m)| {
            std::iter::once(m.id.as_str()).chain(m.provides.iter().map(String::as_str))
        })
        .collect();
    let mut issues = vec![];
    for (mod_id, paths) in by_id {
        if paths.len() > 1 {
            issues.push(AnalysisIssue::DuplicateModId {
                mod_id,
                file_names: paths.into_iter().collect(),
            });
        }
    }
    let mut client_only = BTreeSet::new();
    let mut missing = BTreeSet::new();
    for (file, m) in &mods {
        if destination == AnalysisDestination::Server
            && m.environment == Some(Environment::Client)
            && client_only.insert((&m.id, file))
        {
            issues.push(AnalysisIssue::ClientOnly {
                mod_id: m.id.clone(),
                file_name: file.clone(),
            });
        }
        for dep in &m.dependencies {
            if !matches!(
                dep.relation.as_str(),
                "depends"
                    | "required"
                    | "requires"
                    | "requiredMods"
                    | "required-after"
                    | "required-before"
            ) || matches!(
                dep.id.as_str(),
                "minecraft" | "java" | "fabricloader" | "quilt_loader" | "forge" | "neoforge"
            ) || installed.contains(dep.id.as_str())
                || matches!(
                    (&dep.side, destination),
                    (Some(Environment::Client), AnalysisDestination::Server)
                        | (Some(Environment::Server), AnalysisDestination::Client)
                )
            {
                continue;
            }
            let required_version = (!dep.versions.is_empty()).then(|| dep.versions.join(" || "));
            if missing.insert((&m.id, file, &dep.id, required_version.clone())) {
                issues.push(AnalysisIssue::MissingRequiredDependency {
                    mod_id: m.id.clone(),
                    file_name: file.clone(),
                    dependency_id: dep.id.clone(),
                    required_version,
                });
            }
        }
    }
    Ok(AnalysisResult {
        instance: instance.id.clone(),
        destination,
        issues,
        unreadable,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, io::Write};

    #[test]
    fn analysis_uses_explicit_side_required_deps_and_provided_ids() {
        let dir = tempfile::tempdir().unwrap();
        let mods = dir.path().join("mods");
        fs::create_dir(&mods).unwrap();
        for (file, json) in [
            (
                "one.jar",
                r#"{"id":"map","environment":"client","depends":{"alias":"*","missing":">=1","minecraft":"*"},"suggests":{"optional":"*"}}"#,
            ),
            ("two.jar", r#"{"id":"map","provides":["alias"]}"#),
        ] {
            let mut jar = zip::ZipWriter::new(fs::File::create(mods.join(file)).unwrap());
            jar.start_file("fabric.mod.json", zip::write::SimpleFileOptions::default())
                .unwrap();
            jar.write_all(json.as_bytes()).unwrap();
            jar.finish().unwrap();
        }
        fs::write(mods.join("broken.jar"), b"broken").unwrap();
        let instance = Instance {
            id: "x".into(),
            name: "x".into(),
            root: dir.path().to_owned(),
            launcher: Launcher::Folder,
            loader: Loader::Fabric,
            version: McVersion {
                release: "1.21".into(),
                data_version: None,
            },
        };
        let server = analyze(&instance, AnalysisDestination::Server).unwrap();
        assert_eq!(server.unreadable[0].file_name, "broken.jar");
        assert_eq!(
            server.issues,
            [
                AnalysisIssue::DuplicateModId {
                    mod_id: "map".into(),
                    file_names: vec!["one.jar".into(), "two.jar".into()]
                },
                AnalysisIssue::ClientOnly {
                    mod_id: "map".into(),
                    file_name: "one.jar".into()
                },
                AnalysisIssue::MissingRequiredDependency {
                    mod_id: "map".into(),
                    file_name: "one.jar".into(),
                    dependency_id: "missing".into(),
                    required_version: Some(">=1".into())
                },
            ]
        );
        assert_eq!(
            analyze(&instance, AnalysisDestination::Client)
                .unwrap()
                .issues
                .len(),
            2
        );
    }
}
