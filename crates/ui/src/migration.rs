use carryover_types::{
    Category, ConflictPolicy, Destination, DetectedCategory, EngineError, Instance, Loader,
    McVersion, PlanRequest,
};
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};
use std::{
    collections::{BTreeMap, HashSet},
    path::{Component, Path},
    sync::Arc,
};
use unicode_normalization::UnicodeNormalization;

use crate::controller::{parse_mod_loader, AppController, ControllerCommand, MigrateDetectView};
use crate::{CategoryItem, InstanceItem, MainWindow, MigrationDraft, RemapRow};

pub const VISIBLE_CATEGORIES: &[Category] = &[
    Category::Worlds,
    Category::Servers,
    Category::Options,
    Category::ModConfigs,
    Category::ResourcePacks,
    Category::ShaderPacks,
    Category::Xaero,
    Category::Litematica,
    Category::Schematics,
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

fn includes_xaero(items: &[CategoryItem]) -> bool {
    items
        .iter()
        .zip(VISIBLE_CATEGORIES)
        .any(|(item, category)| *category == Category::Xaero && item.checked && item.enabled)
}

// Match migrators::xaero::validate_remap_table and its portable-component rules.
// The engine also checks that the source keys exist and that mapped folders do not collide on disk.
fn portable_key(name: &str) -> String {
    name.nfkc().flat_map(char::to_uppercase).collect()
}

fn portable_component(name: &str, normalized: &str) -> bool {
    let stem = normalized.split('.').next().unwrap_or_default().trim_end();
    let device = matches!(stem, "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$")
        || ["COM", "LPT"].iter().any(|prefix| {
            stem.strip_prefix(prefix)
                .is_some_and(|n| n.len() == 1 && n.as_bytes()[0].is_ascii_digit())
        });
    matches!(
        Path::new(name).components().collect::<Vec<_>>().as_slice(),
        [Component::Normal(_)]
    ) && !device
        && !normalized.contains("..")
        && !normalized.ends_with([' ', '.'])
        && !normalized.contains(['/', '\\', ':', '<', '>', '"', '|', '?', '*'])
        && !normalized.chars().any(char::is_control)
}

fn remap_errors(rows: &[RemapRow]) -> Vec<&'static str> {
    let mut sources = HashSet::new();
    let mut targets = HashSet::new();
    rows.iter().map(|row| {
        let old = row.old_key.as_str();
        let new = row.new_key.as_str();
        if old.is_empty() || new.is_empty() {
            return "Enter both keys or remove this row.";
        }
        if [old, new].iter().any(|key| !key.strip_prefix("Multiplayer_").is_some_and(|rest| !rest.is_empty())) {
            return "Both keys must start with Multiplayer_ followed by an address.";
        }
        if old.len() > 255 || new.len() > 255 {
            return "Each key must be at most 255 bytes.";
        }
        let target = portable_key(new);
        if !portable_component(old, &portable_key(old)) || !portable_component(new, &target) {
            return "Use one portable folder name per key. Avoid separators, double dots, and trailing spaces or dots.";
        }
        if !sources.insert(old) {
            return "This old key is already listed.";
        }
        if !targets.insert(target) {
            return "This new key is already used, including equivalent spellings.";
        }
        ""
    }).collect()
}

fn remap_request(rows: &[RemapRow]) -> Result<BTreeMap<String, String>, EngineError> {
    if let Some(error) = remap_errors(rows)
        .into_iter()
        .find(|error| !error.is_empty())
    {
        return Err(EngineError::Failed(error.into()));
    }
    Ok(rows
        .iter()
        .map(|row| (row.old_key.to_string(), row.new_key.to_string()))
        .collect())
}

pub fn set_remap_rows(ui: &MainWindow, mut rows: Vec<RemapRow>) {
    let errors = remap_errors(&rows);
    ui.set_remap_invalid(errors.iter().any(|error| !error.is_empty()));
    for (row, error) in rows.iter_mut().zip(errors) {
        row.error = error.into();
    }
    ui.set_remap_rows(ModelRc::new(VecModel::from(rows)));
}

fn connect_remap(ui: &MainWindow) {
    let weak = ui.as_weak();
    ui.on_add_remap(move || {
        let Some(ui) = weak.upgrade() else { return };
        let mut rows: Vec<_> = ui.get_remap_rows().iter().collect();
        rows.push(RemapRow::default());
        set_remap_rows(&ui, rows);
    });
    let weak = ui.as_weak();
    ui.on_remove_remap(move |index| {
        let Some(ui) = weak.upgrade() else { return };
        let mut rows: Vec<_> = ui.get_remap_rows().iter().collect();
        if (index as usize) < rows.len() {
            rows.remove(index as usize);
            set_remap_rows(&ui, rows);
        }
    });
    let weak = ui.as_weak();
    ui.on_edit_remap(move |index, source, key| {
        let Some(ui) = weak.upgrade() else { return };
        let model = ui.get_remap_rows();
        let mut rows: Vec<_> = model.iter().collect();
        let Some(row) = rows.get_mut(index as usize) else {
            return;
        };
        if source {
            row.old_key = key;
        } else {
            row.new_key = key;
        }
        let errors = remap_errors(&rows);
        ui.set_remap_invalid(errors.iter().any(|error| !error.is_empty()));
        // Keep each editor mounted while the user types.
        for (index, (mut row, error)) in rows.into_iter().zip(errors).enumerate() {
            row.error = error.into();
            if model.row_data(index).as_ref() != Some(&row) {
                model.set_row_data(index, row);
            }
        }
    });
}

pub fn prefill_mods(ui: &MainWindow, source_index: i32, target_version: &str) {
    let mut items: Vec<CategoryItem> = ui.get_categories().iter().collect();
    let count = apply_mods_prefill(&mut items);
    ui.set_categories(ModelRc::new(VecModel::from(items)));
    ui.set_migrate_includes_xaero(false);
    set_remap_rows(ui, Vec::new());
    ui.set_includes_mods(count > 0);
    ui.set_category_count(count);
    ui.set_migrate_source_index(source_index);
    ui.set_migrate_dest_index(ui.get_instances().row_count() as i32);
    ui.set_migrate_target_version(target_version.into());
    ui.set_migrate_instance_version(target_version.into());
}

pub fn apply_detect(ui: &MainWindow, view: MigrateDetectView) {
    if let Some(index) = view.source_index {
        if let Some(instance) = ui.get_instances().row_data(index as usize) {
            if ui.get_remap_source() != instance.id {
                set_remap_rows(ui, Vec::new());
                ui.set_remap_source(instance.id);
            }
        }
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
    ui.set_migrate_includes_xaero(includes_xaero(&items));
    ui.set_categories(ModelRc::new(VecModel::from(items)));
    ui.set_category_count(checked_count);
    ui.set_includes_mods(includes_mods);
    ui.set_migrate_found_count(found_count);
}

pub fn connect(ui: &MainWindow, controller: Arc<AppController>) {
    connect_remap(ui);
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
            ui.set_migrate_includes_xaero(includes_xaero(&model.iter().collect::<Vec<_>>()));
            ui.set_category_count(model.iter().filter(|i| i.checked).count() as i32);
        }
    });
    let selector = Arc::clone(&controller);
    let weak = ui.as_weak();
    ui.on_select_migrate_source(move |index| {
        if let Some(ui) = weak.upgrade() {
            set_remap_rows(&ui, Vec::new());
        }
        selector.send(ControllerCommand::SelectMigrateSource(index));
    });
    let retrier = Arc::clone(&controller);
    ui.on_retry_detect(move || {
        retrier.send(ControllerCommand::RetryDetect);
    });
    let weak_plan = ui.as_weak();
    ui.on_create_plan(move |draft| {
        let Some(ui) = weak_plan.upgrade() else {
            return;
        };
        let include: Vec<_> = ui
            .get_categories()
            .iter()
            .zip(VISIBLE_CATEGORIES)
            .filter_map(|(item, &category)| (item.checked && item.enabled).then_some(category))
            .collect();
        // Snapshot the Slint model on the UI thread before sending it to the worker.
        let rows = if include.contains(&Category::Xaero) {
            ui.get_remap_rows().iter().collect()
        } else {
            Vec::new()
        };
        controller.send(ControllerCommand::Plan(draft, include, rows));
    });
}

pub fn request(
    draft: MigrationDraft,
    include: Vec<Category>,
    instances: &[Instance],
    versions: &[McVersion],
    remap_rows: &[RemapRow],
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
    let server_remap = remap_request(remap_rows)?;
    if !server_remap.is_empty() && !include.contains(&Category::Xaero) {
        return Err(EngineError::InvalidPlan);
    }
    Ok(PlanRequest {
        release_channel: Default::default(),
        from: from.id.clone(),
        to,
        include,
        mod_selection: None,
        server_remap,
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

    fn mapping(old: &str, new: &str) -> RemapRow {
        RemapRow {
            old_key: old.into(),
            new_key: new.into(),
            error: Default::default(),
        }
    }

    #[test]
    fn remap_requires_portable_multiplayer_keys_on_both_sides() {
        let old = "Multiplayer_old.example";
        let new = "Multiplayer_new.example";
        let at_limit = format!("Multiplayer_{}", "x".repeat(243));
        let over_limit = format!("{at_limit}x");
        for invalid in [
            "",
            "Singleplayer_world",
            "Multiplayer_",
            "CON",
            "LPT1",
            "Multiplayer_a/b",
            r"Multiplayer_a\b",
            "Multiplayer_a..b",
            "Multiplayer_a.",
            "Multiplayer_a ",
            "Multiplayer_a:b",
            "Multiplayer_a／b",
            "Multiplayer_a\u{7}",
            &over_limit,
        ] {
            assert!(
                remap_request(&[mapping(old, invalid)]).is_err(),
                "{invalid:?}"
            );
            assert!(
                remap_request(&[mapping(invalid, new)]).is_err(),
                "{invalid:?}"
            );
        }
        assert!(remap_request(&[mapping(old, &at_limit)]).is_ok());
        let duplicate_target = remap_errors(&[
            mapping(old, "Multiplayer_Ｆoo"),
            mapping("Multiplayer_other", "Multiplayer_foo"),
        ]);
        assert!(duplicate_target[0].is_empty());
        assert!(duplicate_target[1].contains("already used"));
        assert!(
            remap_errors(&[mapping(old, new), mapping(old, "Multiplayer_other")])[1]
                .contains("old key")
        );
        assert!(remap_request(&[]).unwrap().is_empty());
    }

    #[test]
    fn xaero_card_follows_checked_category() {
        let mut items = default_category_items();
        let index = VISIBLE_CATEGORIES
            .iter()
            .position(|c| *c == Category::Xaero)
            .unwrap();
        items[index].enabled = true;
        assert!(!includes_xaero(&items));
        items[index].checked = true;
        assert!(includes_xaero(&items));
        items[index].checked = false;
        assert!(!includes_xaero(&items));
    }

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
    fn detect_maps_visible_categories_and_disables_unfound_and_non_mods() {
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
        assert_eq!(items.len(), 11);
        assert_eq!(found_count, 5);
        assert_eq!(checked_count, 5);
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

        for (title, details) in [
            ("Xaero’s maps", "2 entries · 10 files · 50.0 KB"),
            ("Litematica", "1 entry · 1 file · 1.0 KB"),
            ("Schematics", "1 entry · 1 file · 1.0 KB"),
        ] {
            let found = items.iter().find(|i| i.title == title).unwrap();
            assert!(found.found && found.enabled && found.checked);
            assert_eq!(found.details, details);
            let (empty, _, _, _) = category_items_from_detected(&[], &items, false);
            let missing = empty.iter().find(|i| i.title == title).unwrap();
            assert!(!missing.found && !missing.enabled && !missing.checked);
            assert_eq!(missing.details, "Nothing found in this instance");
        }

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
            &[],
        )
        .unwrap();
        let xaero_only = vec![Category::Xaero];
        let unchanged = request(
            draft.clone(),
            xaero_only.clone(),
            &instances,
            &versions,
            &[],
        )
        .unwrap();
        assert!(unchanged.server_remap.is_empty());
        let remapped = [mapping(
            "Multiplayer_old.example",
            "Multiplayer_new.example",
        )];
        assert_eq!(
            request(
                draft.clone(),
                xaero_only.clone(),
                &instances,
                &versions,
                &remapped
            )
            .unwrap()
            .server_remap,
            [(
                "Multiplayer_old.example".to_owned(),
                "Multiplayer_new.example".to_owned()
            )]
            .into()
        );
        assert!(request(
            draft.clone(),
            vec![Category::Options],
            &instances,
            &versions,
            &remapped
        )
        .is_err());
        let invalid = [mapping("Multiplayer_old.example", "")];
        assert!(request(draft.clone(), xaero_only, &instances, &versions, &invalid).is_err());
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
                &[],
            ),
            Err(EngineError::InvalidPlan)
        );
    }
}
