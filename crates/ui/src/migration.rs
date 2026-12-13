use carryover_types::{
    Category, ConflictPolicy, Destination, DetectedCategory, EngineError, Instance, Loader,
    McVersion, PlanRequest,
};
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};
use std::sync::Arc;

use crate::controller::{parse_mod_loader, AppController, ControllerCommand, MigrateDetectView};
use crate::{CategoryItem, InstanceItem, MainWindow, MigrationDraft};

pub const VISIBLE_CATEGORIES: &[Category] = &[
    Category::Worlds,
    Category::Servers,
    Category::Options,
    Category::ModConfigs,
    Category::ResourcePacks,
    Category::ShaderPacks,
    Category::Screenshots,
    Category::Mods,
];

pub const CATEGORIES: &[(Category, &str, &str)] = &[
    (Category::Worlds, "Worlds", "Saved worlds and player data"),
    (
        Category::Servers,
        "Servers",
        "Saved multiplayer server list",
    ),
    (
        Category::Options,
        "Options",
        "Controls, audio and video settings",
    ),
    (
        Category::ModConfigs,
        "Mod configs",
        "Settings for installed mods",
    ),
    (
        Category::ResourcePacks,
        "Resource packs",
        "Textures, sounds and language packs",
    ),
    (
        Category::ShaderPacks,
        "Shader packs",
        "Lighting and visual effects",
    ),
    (
        Category::Xaero,
        "Xaero’s maps",
        "Map tiles and saved waypoints",
    ),
    (
        Category::Litematica,
        "Litematica",
        "Mod settings and placements",
    ),
    (
        Category::Schematics,
        "Schematics",
        "Saved building blueprints",
    ),
    (
        Category::Screenshots,
        "Screenshots",
        "Images captured in game",
    ),
    (
        Category::Mods,
        "Mods",
        "Compatible builds for the target version",
    ),
];

pub fn set_choices(ui: &MainWindow, items: &[InstanceItem]) {
    let mut labels: Vec<SharedString> = items
        .iter()
        .map(|i| format!("{} · {} {}", i.name, i.loader, i.version).into())
        .collect();
    ui.set_sources(ModelRc::new(VecModel::from(labels.clone())));
    let idx = ui.get_migrate_source_index();
    if idx < 0 || idx as usize >= items.len() {
        ui.set_migrate_source_index(0);
    }
    labels.push("New instance...".into());
    ui.set_destinations(ModelRc::new(VecModel::from(labels)));
}

pub fn default_category_items() -> Vec<CategoryItem> {
    VISIBLE_CATEGORIES
        .iter()
        .filter_map(|&category| {
            CATEGORIES
                .iter()
                .find(|entry| entry.0 == category)
                .map(|&(_, title, description)| CategoryItem {
                    title: title.into(),
                    description: description.into(),
                    details: String::new().into(),
                    checked: false,
                    enabled: false,
                    found: false,
                })
        })
        .collect()
}

fn count_label(count: u64, singular: &str, plural: &str) -> String {
    format!("{count} {}", if count == 1 { singular } else { plural })
}

pub fn format_detected_details(entry: &DetectedCategory) -> String {
    format!(
        "{} · {} · {}",
        count_label(entry.entries, "entry", "entries"),
        count_label(entry.files, "file", "files"),
        crate::review::size(entry.bytes.into()),
    )
}

pub fn category_items_from_detected(
    detected: &[DetectedCategory],
    previous: &[CategoryItem],
    mods_only_default: bool,
) -> (Vec<CategoryItem>, i32, bool, i32) {
    let mut items = Vec::with_capacity(VISIBLE_CATEGORIES.len());
    let mut checked_count = 0;
    let mut found_count = 0;
    let mut includes_mods = false;

    for &category in VISIBLE_CATEGORIES {
        let Some(&(_, title, description)) = CATEGORIES.iter().find(|entry| entry.0 == category)
        else {
            continue;
        };
        let found_entry = detected
            .iter()
            .find(|d| d.category == category && (d.entries > 0 || d.files > 0));
        let prev = previous.iter().find(|p| p.title.as_str() == title);
        let (details, checked, enabled, found) = match found_entry {
            Some(entry) => {
                found_count += 1;
                let checked = if mods_only_default {
                    category == Category::Mods
                } else {
                    prev.is_none_or(|p| !p.found || p.checked)
                };
                if checked {
                    checked_count += 1;
                    if category == Category::Mods {
                        includes_mods = true;
                    }
                }
                (format_detected_details(entry), checked, true, true)
            }
            None => (
                "Nothing found in this instance".to_owned(),
                false,
                false,
                false,
            ),
        };

        items.push(CategoryItem {
            title: title.into(),
            description: description.into(),
            details: details.into(),
            checked,
            enabled,
            found,
        });
    }

    (items, checked_count, includes_mods, found_count)
}

pub fn apply_mods_prefill(items: &mut [CategoryItem]) -> i32 {
    let mut checked = 0;
    for (item, &category) in items.iter_mut().zip(VISIBLE_CATEGORIES.iter()) {
        item.checked = category == Category::Mods && (item.enabled || !item.found);
        if item.checked {
            checked += 1;
        }
    }
    checked
}

pub fn prefill_mods(ui: &MainWindow, source_index: i32, target_version: &str) {
    let mut items: Vec<CategoryItem> = ui.get_categories().iter().collect();
    let count = apply_mods_prefill(&mut items);
    ui.set_categories(ModelRc::new(VecModel::from(items)));
    ui.set_includes_mods(count > 0);
    ui.set_category_count(count);
    ui.set_migrate_source_index(source_index);
    ui.set_migrate_dest_index(ui.get_instances().row_count() as i32);
    ui.set_migrate_target_version(target_version.into());
    ui.set_migrate_instance_version(target_version.into());
}

pub fn apply_detect(ui: &MainWindow, view: MigrateDetectView) {
    if let Some(index) = view.source_index {
        ui.set_migrate_source_index(index);
    }
    ui.set_migrate_detect_loading(view.loading);
    ui.set_migrate_detect_error(view.error.clone().unwrap_or_default().into());
    ui.set_migrate_detect_error_details(view.error_details.clone().unwrap_or_default().into());
    if view.loading || view.error.is_some() {
        return;
    }
    let previous: Vec<CategoryItem> = ui.get_categories().iter().collect();
    let (items, checked_count, includes_mods, found_count) =
        category_items_from_detected(&view.categories, &previous, view.mods_only_default);
    ui.set_categories(ModelRc::new(VecModel::from(items)));
    ui.set_category_count(checked_count);
    ui.set_includes_mods(includes_mods);
    ui.set_migrate_found_count(found_count);
}

pub fn connect(ui: &MainWindow, controller: Arc<AppController>) {
    let items = default_category_items();
    ui.set_categories(ModelRc::new(VecModel::from(items)));
    let weak = ui.as_weak();
    ui.on_toggle_category(move |index| {
        let Some(ui) = weak.upgrade() else { return };
        let model = ui.get_categories();
        if let Some(mut item) = model.row_data(index as usize) {
            if !item.enabled {
                return;
            }
            item.checked = !item.checked;
            model.set_row_data(index as usize, item);
            ui.set_includes_mods(
                model
                    .iter()
                    .zip(VISIBLE_CATEGORIES.iter())
                    .any(|(item, &c)| item.checked && c == Category::Mods),
            );
            ui.set_category_count(model.iter().filter(|i| i.checked).count() as i32);
        }
    });
    let selector = Arc::clone(&controller);
    ui.on_select_migrate_source(move |index| {
        selector.send(ControllerCommand::SelectMigrateSource(index));
    });
    let retrier = Arc::clone(&controller);
    ui.on_retry_detect(move || {
        retrier.send(ControllerCommand::RetryDetect);
    });
    let weak_plan = ui.as_weak();
    ui.on_create_plan(move |draft| {
        let include: Vec<Category> = weak_plan
            .upgrade()
            .map(|ui| {
                ui.get_categories()
                    .iter()
                    .zip(VISIBLE_CATEGORIES.iter())
                    .filter_map(|(item, &category)| {
                        (item.checked && item.enabled).then_some(category)
                    })
                    .collect()
            })
            .unwrap_or_default();
        controller.send(ControllerCommand::Plan(draft, include));
    });
}

pub fn request(
    draft: MigrationDraft,
    include: Vec<Category>,
    instances: &[Instance],
    versions: &[McVersion],
) -> Result<PlanRequest, EngineError> {
    let lookup = |id: &str| {
        instances
            .iter()
            .find(|i| i.id == id)
            .ok_or_else(|| EngineError::UnknownInstance(id.into()))
    };
    let from = lookup(&draft.source)?;
    if include.is_empty() {
        return Err(EngineError::Failed("Choose at least one category.".into()));
    }
    let version = |s: &str| {
        versions
            .iter()
            .find(|v| v.release == s.trim())
            .cloned()
            .unwrap_or_else(|| McVersion {
                release: s.trim().into(),
                data_version: None,
            })
    };
    let to = if draft.destination.is_empty() {
        let name = draft.name.trim();
        if name.is_empty()
            || matches!(name, "." | "..")
            || name.contains(['/', '\\', ':', '\0'])
            || draft.version.trim().is_empty()
        {
            return Err(EngineError::Failed(
                "Enter a valid instance name and Minecraft version.".into(),
            ));
        }
        let loader = match draft.loader.as_str() {
            "Vanilla" => Loader::Vanilla,
            other => parse_mod_loader(other).ok_or(EngineError::InvalidPlan)?,
        };
        Destination::NewInstance {
            name: name.into(),
            version: version(&draft.version),
            loader,
            launcher: from.launcher,
        }
    } else {
        let dest = lookup(&draft.destination)?;
        if dest.id == from.id {
            return Err(EngineError::SameInstance);
        }
        Destination::Existing(dest.id.clone())
    };
    if draft.policy == 2 && include.contains(&Category::Mods) {
        return Err(EngineError::InvalidPlan);
    }
    Ok(PlanRequest {
        from: from.id.clone(),
        to,
        include,
        mod_selection: None,
        server_remap: Default::default(),
        target_version: (!draft.target.trim().is_empty()).then(|| version(&draft.target)),
        conflict_policy: match draft.policy {
            0 => ConflictPolicy::Overwrite,
            1 => ConflictPolicy::Skip,
            2 => ConflictPolicy::KeepBoth,
            _ => return Err(EngineError::InvalidPlan),
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefill_mods_ticks_only_mods_category() {
        let mut items = default_category_items();
        items[0].checked = true;
        let count = apply_mods_prefill(&mut items);
        assert_eq!(count, 1);
        for (item, &category) in items.iter().zip(VISIBLE_CATEGORIES.iter()) {
            assert_eq!(item.checked, category == Category::Mods);
        }
    }

    #[test]
    fn detect_maps_visible_categories_hides_deferred_and_disables_unfound_and_non_mods() {
        let detected = vec![
            DetectedCategory {
                category: Category::Worlds,
                entries: 1,
                files: 12,
                bytes: 81_000_000,
            },
            DetectedCategory {
                category: Category::Xaero,
                entries: 2,
                files: 10,
                bytes: 50_000,
            },
            DetectedCategory {
                category: Category::Litematica,
                entries: 1,
                files: 1,
                bytes: 1_000,
            },
            DetectedCategory {
                category: Category::Schematics,
                entries: 1,
                files: 1,
                bytes: 1_000,
            },
            DetectedCategory {
                category: Category::Mods,
                entries: 3,
                files: 3,
                bytes: 2_400_000,
            },
        ];

        let (items, checked_count, includes_mods, found_count) =
            category_items_from_detected(&detected, &[], false);
        assert_eq!(items.len(), 8);
        assert!(!items.iter().any(|i| matches!(
            i.title.as_str(),
            "Xaero’s maps" | "Litematica" | "Schematics"
        )));
        assert_eq!(found_count, 2);
        assert_eq!(checked_count, 2);
        assert!(includes_mods);

        let worlds = items.iter().find(|i| i.title == "Worlds").unwrap();
        assert!(worlds.found);
        assert!(worlds.enabled);
        assert!(worlds.checked);
        assert_eq!(worlds.details, "1 entry · 12 files · 81.0 MB");

        let servers = items.iter().find(|i| i.title == "Servers").unwrap();
        assert!(!servers.found);
        assert!(!servers.enabled);
        assert!(!servers.checked);
        assert_eq!(servers.details, "Nothing found in this instance");

        let mods = items.iter().find(|i| i.title == "Mods").unwrap();
        assert!(mods.found);
        assert!(mods.enabled);
        assert!(mods.checked);
        assert_eq!(mods.details, "3 entries · 3 files · 2.4 MB");

        let (mods_only_items, mods_only_checked, mods_only_inc, _) =
            category_items_from_detected(&detected, &[], true);
        assert_eq!(mods_only_checked, 1);
        assert!(mods_only_inc);
        assert!(
            !mods_only_items
                .iter()
                .find(|i| i.title == "Worlds")
                .unwrap()
                .checked
        );
        assert!(
            mods_only_items
                .iter()
                .find(|i| i.title == "Mods")
                .unwrap()
                .checked
        );
    }

    #[test]
    fn request_allows_combined_stage3_categories_and_blocks_keep_both_with_mods() {
        use carryover_types::Launcher;
        let instances = vec![
            Instance {
                id: "src".into(),
                name: "Source".into(),
                root: "/tmp/src".into(),
                launcher: Launcher::Folder,
                loader: Loader::Fabric,
                version: McVersion {
                    release: "1.21.4".into(),
                    data_version: Some(4189),
                },
            },
            Instance {
                id: "dst".into(),
                name: "Dest".into(),
                root: "/tmp/dst".into(),
                launcher: Launcher::Folder,
                loader: Loader::Fabric,
                version: McVersion {
                    release: "1.21.1".into(),
                    data_version: Some(3955),
                },
            },
        ];
        let versions = vec![McVersion {
            release: "1.21.1".into(),
            data_version: Some(3955),
        }];
        let draft = MigrationDraft {
            source: "src".into(),
            destination: "dst".into(),
            target: "1.21.1".into(),
            policy: 2,
            ..Default::default()
        };
        let req = request(
            draft.clone(),
            vec![Category::Worlds, Category::Options, Category::ModConfigs],
            &instances,
            &versions,
        )
        .unwrap();
        assert_eq!(req.conflict_policy, ConflictPolicy::KeepBoth);
        assert_eq!(
            req.target_version.as_ref().and_then(|v| v.data_version),
            Some(3955)
        );
        assert_eq!(
            request(
                draft,
                vec![Category::Worlds, Category::Mods],
                &instances,
                &versions,
            ),
            Err(EngineError::InvalidPlan)
        );
    }
}
