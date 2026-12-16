use carryover_types::{
    Category, ConflictPolicy, Destination, EngineError, Instance, Loader, McVersion, PlanRequest,
};
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};
use std::sync::Arc;

use crate::controller::{parse_mod_loader, AppController, ControllerCommand};
use crate::{CategoryItem, InstanceItem, MainWindow, MigrationDraft};

pub const REAL_MOD_UPDATES_AVAILABLE: bool = true;
pub const REAL_PLANNING_AVAILABLE: bool = false;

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
    CATEGORIES
        .iter()
        .map(|&(_, title, description)| CategoryItem {
            title: title.into(),
            description: description.into(),
            checked: false,
        })
        .collect()
}

pub fn apply_mods_prefill(items: &mut [CategoryItem]) -> i32 {
    let mut checked = 0;
    for (item, &(category, _, _)) in items.iter_mut().zip(CATEGORIES.iter()) {
        item.checked = category == Category::Mods;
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
    ui.set_includes_mods(true);
    ui.set_category_count(count);
    ui.set_migrate_source_index(source_index);
    ui.set_migrate_target_version(target_version.into());
    ui.set_migrate_instance_version(target_version.into());
}

pub fn connect(ui: &MainWindow, controller: Arc<AppController>) {
    ui.set_real_planning_available(REAL_PLANNING_AVAILABLE);
    let items = default_category_items();
    ui.set_categories(ModelRc::new(VecModel::from(items)));
    let weak = ui.as_weak();
    ui.on_toggle_category(move |index| {
        let Some(ui) = weak.upgrade() else { return };
        let model = ui.get_categories();
        if let Some(mut item) = model.row_data(index as usize) {
            item.checked = !item.checked;
            model.set_row_data(index as usize, item);
            ui.set_includes_mods(
                model
                    .iter()
                    .zip(CATEGORIES.iter())
                    .any(|(item, c)| item.checked && c.0 == Category::Mods),
            );
            ui.set_category_count(model.iter().filter(|i| i.checked).count() as i32);
        }
    });
    let weak = ui.as_weak();
    ui.on_create_plan(move |draft| {
        let Some(ui) = weak.upgrade() else { return };
        let include = if ui.get_data_source() == crate::DataSource::MyFolders {
            vec![Category::Mods]
        } else {
            ui.get_categories()
                .iter()
                .zip(CATEGORIES)
                .filter(|(item, _)| item.checked)
                .map(|(_, entry)| entry.0)
                .collect()
        };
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
        release_channel: Default::default(),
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
        for (item, &(category, _, _)) in items.iter().zip(CATEGORIES.iter()) {
            assert_eq!(item.checked, category == Category::Mods);
        }
    }
}
