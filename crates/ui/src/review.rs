use crate::{
    controller::{AppController, ControllerCommand},
    migration::CATEGORIES,
    MainWindow, ReviewAction, ReviewWarning,
};
use carryover_types::{ActionKind, Category, Destination, Instance, Plan, Warning};
use slint::{ModelRc, VecModel};
use std::{collections::HashSet, path::Path, sync::Arc};

#[derive(Debug, Clone, PartialEq)]
pub struct Review {
    pub revision: i32,
    pub actions: Vec<ReviewAction>,
    pub warnings: Vec<ReviewWarning>,
    pub route: String,
    pub root: String,
    pub count: i32,
    pub size: String,
    pub replacements: i32,
    pub has_worlds: bool,
    pub inplace_mods: bool,
    pub confirm_summary: String,
    pub has_xaero: bool,
    pub has_schematics: bool,
}

pub fn size(bytes: u128) -> String {
    for (unit, scale) in [
        ("TB", 1_000_000_000_000),
        ("GB", 1_000_000_000),
        ("MB", 1_000_000),
        ("KB", 1000),
    ] {
        if bytes >= scale {
            return format!("{:.1} {unit}", bytes as f64 / scale as f64);
        }
    }
    format!("{bytes} B")
}

pub fn path(p: &Path) -> String {
    if p.as_os_str().is_empty() {
        return "—".into();
    }
    p.to_str()
        .map(str::to_owned)
        .unwrap_or_else(|| format!("{p:?}"))
}

fn category(c: Category) -> &'static str {
    CATEGORIES
        .iter()
        .find(|entry| entry.0 == c)
        .map_or("Other", |entry| entry.1)
}

// The engine emits up to this many named entries and a category-only warning for overflow.
const COMPATIBILITY_WARNING_CAP: usize = 50;

fn warning(w: &Warning, plan: &Plan, stream: &[Warning]) -> ReviewWarning {
    #[allow(unreachable_patterns)] // Keep future contract additions visible until their copy is reviewed.
    let (text, urgent) = match w {
        Warning::SymlinkSkipped { relative_path, .. } => (
            format!("A shortcut (symbolic link) at {} was not copied.", path(relative_path)),
            false,
        ),
        Warning::MissingDependency{mod_name,dependency} => (format!("{mod_name} needs {dependency}, which isn't installed. Carryover doesn't install dependencies yet."),false),
        Warning::GameRunning => (
            "Minecraft is running. Close it before migrating to avoid changing open files.".into(),
            true,
        ),
        Warning::Downgrade { from, to } => (
            format!(
                "Downgrading from Minecraft {} to {} moves to an older version. Worlds may become corrupt or lose newer blocks and items, and older mods or options may fail to load.",
                from.release, to.release
            ),
            true,
        ),
        Warning::DestinationExists { action_id } => {
            let file = plan.actions.iter().find(|a| &a.id == action_id)
                .map(|a| path(a.source.file_name().map(Path::new).unwrap_or(&a.destination)))
                .unwrap_or_else(|| action_id.clone());
            (format!("{file} already exists in the destination. Check the action below."), false)
        }
        Warning::ReviewCompatibility { category: c, entry } => {
            let cat = category(*c);
            let at_entry_cap = |warnings: &[Warning]| {
                warnings.iter().filter(|w| matches!(
                    w, Warning::ReviewCompatibility { category, entry: Some(_) } if category == c
                )).take(COMPATIBILITY_WARNING_CAP).count() == COMPATIBILITY_WARNING_CAP
            };
            let text = match entry.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                Some(name) if *c == Category::Worlds => format!(
                    "World \"{name}\": check compatibility with the destination Minecraft version."
                ),
                Some(name) if *c == Category::ModConfigs => format!(
                    "Config \"{name}\": check manually for compatibility and mod ownership before continuing."
                ),
                Some(name) if *c == Category::Schematics => format!(
                    "Schematic \"{name}\": check compatibility with the destination Minecraft version."
                ),
                Some(name) => format!(
                    "{cat} \"{name}\": check compatibility with the destination version and loader."
                ),
                None if at_entry_cap(&plan.warnings) || at_entry_cap(stream) => format!(
                    "Check compatibility for the listed {cat} entries and others in this category. Up to {COMPATIBILITY_WARNING_CAP} entries are listed."
                ),
                None => format!(
                    "Check compatibility with the destination version and loader for {cat}."
                ),
            };
            (text, false)
        }
        _ => (
            "The engine flagged another migration risk. Review the plan before continuing.".into(),
            true,
        ),
    };
    ReviewWarning {
        text: text.into(),
        urgent,
    }
}

pub const UNSAFE: &str = "This update plan can't be reviewed safely";

pub fn inplace(plan: &Plan) -> bool {
    matches!(&plan.request.to,Destination::Existing(id) if id==&plan.request.from)
        && plan.request.include == [Category::Mods]
}

pub fn valid(plan: &Plan) -> bool {
    let mut ids = HashSet::new();
    if plan
        .actions
        .iter()
        .any(|a| !ids.insert(&a.id) || (a.kind == ActionKind::Skip && a.selected))
    {
        return false;
    }
    let mut actions = plan.actions.iter().peekable();
    while let Some(a) = actions.next() {
        if a.kind == ActionKind::Delete {
            return false;
        }
        if inplace(plan) {
            if a.category != Category::Mods {
                return false;
            }
            match a.kind {
                ActionKind::Skip => continue,
                ActionKind::Download { .. }
                    if a.source.file_name().is_some() && a.destination.file_name().is_some() => {}
                _ => return false,
            }
            if a.source.as_os_str() != a.destination.as_os_str()
                && !actions.next().is_some_and(|d| {
                    d.kind == ActionKind::Delete
                        && d.category == Category::Mods
                        && d.source.as_os_str().is_empty()
                        && d.destination.as_os_str() == a.source.as_os_str()
                        && d.selected == a.selected
                })
            {
                return false;
            }
        } else if a.category == Category::Mods
            && matches!(a.kind, ActionKind::Copy | ActionKind::Download { .. })
        {
            if let Some(d) = actions.peek().copied() {
                if d.kind == ActionKind::Delete {
                    actions.next();
                    let valid_pair = d.category == Category::Mods
                        && d.source.as_os_str().is_empty()
                        && d.destination.file_name().is_some()
                        && d.selected == a.selected
                        && a.id
                            .strip_prefix("mod:")
                            .is_some_and(|name| d.id == format!("retire:{name}"));
                    if !valid_pair {
                        return false;
                    }
                }
            }
        }
    }
    true
}

pub fn toggle(plan: &mut Plan, id: &str) {
    if !valid(plan) {
        return;
    }
    if let Some(i) = plan
        .actions
        .iter()
        .position(|a| a.id == id && !matches!(a.kind, ActionKind::Skip | ActionKind::Delete))
    {
        let checked = !plan.actions[i].selected;
        plan.actions[i].selected = checked;
        if let Some(d) = plan
            .actions
            .get_mut(i + 1)
            .filter(|d| d.kind == ActionKind::Delete)
        {
            d.selected = checked
        }
    }
}

pub fn build(
    plan: &Plan,
    stream: &[Warning],
    instances: &[Instance],
    mods: &[carryover_types::ModInfo],
) -> Review {
    let name = |id: &str| {
        instances
            .iter()
            .find(|i| i.id == id)
            .map_or_else(|| id.to_owned(), |i| i.name.clone())
    };
    let to = match &plan.request.to {
        Destination::Existing(id) => name(id),
        Destination::NewInstance { name, .. } => name.clone(),
    };
    let mut seen = HashSet::new();
    let warnings = plan
        .warnings
        .iter()
        .chain(stream)
        .filter(|w| seen.insert(*w))
        .map(|w| warning(w, plan, stream))
        .collect();
    let mut actions = Vec::new();
    let mut count = 0;
    let mut bytes = 0u128;
    let mut replacements = 0;
    let mut has_worlds = false;
    let mut selected_categories = Vec::new();
    let inplace_mods = inplace(plan);
    // Group only the projection. Execute receives the original engine order.
    let mut groups = HashSet::new();
    for c in plan
        .actions
        .iter()
        .map(|a| a.category)
        .filter(|c| groups.insert(*c))
    {
        let cat_actions: Vec<&carryover_types::Action> =
            plan.actions.iter().filter(|a| a.category == c).collect();
        let mut emitted = 0usize;
        for (index, a) in cat_actions.iter().enumerate() {
            if c == Category::Mods
                && a.kind == ActionKind::Delete
                && (inplace_mods
                    || (index > 0
                        && matches!(
                            cat_actions[index - 1].kind,
                            ActionKind::Copy | ActionKind::Download { .. }
                        )))
            {
                continue;
            }
            let has_paired_retire = c == Category::Mods
                && matches!(a.kind, ActionKind::Copy | ActionKind::Download { .. })
                && cat_actions
                    .get(index + 1)
                    .is_some_and(|next| next.kind == ActionKind::Delete);
            let title = if let ActionKind::Download {
                project_id,
                version_id,
                ..
            } = &a.kind
            {
                mods.iter().find_map(|m| match &m.status {
                    carryover_types::UpdateStatus::Available {
                        version,
                        version_id: id,
                        ..
                    } if id == version_id
                        && m.project_id.as_ref() == Some(project_id)
                        && a.source.file_name() == Some(m.file_name.as_ref()) =>
                    {
                        Some(format!("{} {} → {}", m.name, m.installed, version))
                    }
                    _ => None,
                })
            } else {
                None
            };
            let kind = match a.kind {
                ActionKind::Copy => "Copy",
                ActionKind::Overwrite => "Overwrite",
                ActionKind::CopyAs => "CopyAs",
                ActionKind::Skip => "Skip",
                ActionKind::Create => "Create",
                ActionKind::Download { .. } => "Download",
                ActionKind::Delete => "Delete",
                ActionKind::WriteFile { .. } => "WriteFile",
            };
            let replaces = (inplace_mods && matches!(a.kind, ActionKind::Download { .. }))
                || has_paired_retire
                || matches!(a.kind, ActionKind::Overwrite | ActionKind::Delete);
            if a.selected {
                count += 1;
                bytes += u128::from(a.size_bytes);
                replacements += i32::from(replaces);
                if c == Category::Worlds {
                    has_worlds = true;
                }
                let cat_label = category(c);
                if !selected_categories.contains(&cat_label) {
                    selected_categories.push(cat_label);
                }
            }
            let (badge_text, badge_tooltip) = if c == Category::ModConfigs {
                (
                    "check manually".to_owned(),
                    "Mod config ownership is guessed by matching mod IDs against top-level config names. Custom or shared config names may be ambiguous — check manually before continuing."
                        .to_owned(),
                )
            } else {
                (String::new(), String::new())
            };
            let rename = a
                .source
                .file_name()
                .zip(a.destination.file_name())
                .filter(|(source, destination)| source != destination);
            let rename_label = rename.map(|(source, destination)| {
                format!(
                    "{} → {}",
                    path(Path::new(source)),
                    path(Path::new(destination))
                )
            });
            actions.push(ReviewAction {
                group: if let Some(title) = title {
                    title.into()
                } else if emitted == 0 {
                    category(c).into()
                } else {
                    Default::default()
                },
                id: a.id.clone().into(),
                checked: a.selected,
                skip: a.kind == ActionKind::Skip,
                replaces,
                kind: kind.into(),
                source: path(&a.source).into(),
                destination: path(&a.destination).into(),
                renamed: rename_label.is_some(),
                rename_label: rename_label.unwrap_or_default().into(),
                size: size(a.size_bytes.into()).into(),
                badge_text: badge_text.into(),
                badge_tooltip: badge_tooltip.into(),
                prominent_size: c == Category::Worlds || a.size_bytes >= 10_000_000,
            });
            emitted += 1;
        }
    }
    let total_size = size(bytes);
    let action_noun = if count == 1 { "action" } else { "actions" };
    let confirm_summary = if inplace_mods {
        let mod_noun = if count == 1 { "mod" } else { "mods" };
        let file_noun = if count == 1 { "file" } else { "files" };
        format!(
            "Carryover will download {count} {file_noun} from Modrinth ({total_size}) and replace {count} {mod_noun}. Old files are backed up first and can be restored with Undo."
        )
    } else {
        let cat_summary = if selected_categories.is_empty() {
            "selected categories".to_owned()
        } else {
            selected_categories.join(", ")
        };
        let mut summary =
            format!("Carryover will run {count} {action_noun} ({total_size}) for {cat_summary}.");
        if replacements > 0 {
            let replace_noun = if replacements == 1 {
                "1 existing file will be replaced."
            } else {
                "Existing conflicting files will be replaced."
            };
            summary.push(' ');
            summary.push_str(replace_noun);
        }
        if matches!(plan.request.to, Destination::NewInstance { .. }) {
            summary.push_str(" The new destination folder will be created.");
        }
        summary.push_str(" Old files are backed up first and can be restored with Undo.");
        summary
    };
    Review {
        revision: 0,
        root: String::new(),
        actions,
        warnings,
        count,
        size: total_size,
        replacements,
        has_worlds,
        inplace_mods,
        confirm_summary,
        has_xaero: plan.request.include.contains(&Category::Xaero),
        has_schematics: plan.request.include.contains(&Category::Schematics),
        route: format!("{} → {to}", name(&plan.request.from)),
    }
}

pub fn apply(ui: &MainWindow, view: Option<Box<Review>>) {
    ui.set_confirm_run(false);
    ui.set_reviewing(view.is_some());
    if let Some(v) = view {
        ui.set_review_revision(v.revision);
        ui.set_review_actions(ModelRc::new(VecModel::from(v.actions)));
        ui.set_review_warnings(ModelRc::new(VecModel::from(v.warnings)));
        ui.set_run_path(v.root.into());
        ui.set_review_count(v.count);
        ui.set_review_size(v.size.into());
        ui.set_review_route(v.route.into());
        ui.set_replacements(v.replacements);
        ui.set_review_has_worlds(v.has_worlds);
        ui.set_review_inplace_mods(v.inplace_mods);
        ui.set_review_has_xaero(v.has_xaero);
        ui.set_review_has_schematics(v.has_schematics);
        ui.set_review_confirm_summary(v.confirm_summary.into());
    }
}

pub fn connect(ui: &MainWindow, controller: Arc<AppController>) {
    let c = controller.clone();
    ui.on_toggle_action(move |id| c.send(ControllerCommand::ToggleAction(id.to_string())));
    let c = controller.clone();
    ui.on_edit_migration(move || c.send(ControllerCommand::EditMigration));
    ui.on_execute_plan(move |keep_going, closed, revision| {
        controller.send(ControllerCommand::Execute(keep_going, closed, revision))
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use carryover_types::{Action, ConflictPolicy, McVersion, PlanRequest};
    use std::path::PathBuf;

    #[test]
    fn rename_uses_file_names_and_preserves_the_kind() {
        use carryover_types::{Action, ConflictPolicy, PlanRequest};
        let plan = Plan {
            fingerprint: "test".into(),
            request: PlanRequest {
                release_channel: Default::default(),
                from: "source".into(),
                to: Destination::Existing("destination".into()),
                include: vec![Category::Xaero],
                target_version: None,
                mod_selection: None,
                conflict_policy: ConflictPolicy::Overwrite,
                server_remap: Default::default(),
            },
            actions: vec![Action {
                id: "rename".into(),
                kind: ActionKind::Copy,
                category: Category::Xaero,
                source: "XaeroWorldMap/Multiplayer_old.example".into(),
                destination: "XaeroWorldMap/Multiplayer_new.example".into(),
                size_bytes: 1,
                selected: true,
            }],
            warnings: vec![],
        };
        let view = build(&plan, &[], &[], &[]);
        assert!(view.actions[0].renamed);
        assert_eq!(
            view.actions[0].rename_label,
            "Multiplayer_old.example → Multiplayer_new.example"
        );
        assert_eq!(view.actions[0].kind, "Copy");
    }

    #[test]
    fn review_lists_capped_schematic_entries_once_with_overflow() {
        use carryover_types::{ConflictPolicy, PlanRequest};
        let warnings: Vec<_> = (1..=50)
            .map(|i| Warning::ReviewCompatibility {
                category: Category::Schematics,
                entry: Some(format!("build-{i:02}.litematic")),
            })
            .chain([Warning::ReviewCompatibility {
                category: Category::Schematics,
                entry: None,
            }])
            .collect();
        let plan = Plan {
            fingerprint: "test".into(),
            request: PlanRequest {
                release_channel: Default::default(),
                from: "source".into(),
                to: Destination::Existing("destination".into()),
                include: vec![Category::Schematics, Category::Xaero],
                target_version: None,
                mod_selection: None,
                conflict_policy: ConflictPolicy::Overwrite,
                server_remap: Default::default(),
            },
            actions: Vec::new(),
            warnings: warnings.clone(),
        };
        let view = build(&plan, &warnings, &[], &[]);
        assert!(view.has_schematics && view.has_xaero);
        assert_eq!(view.warnings.len(), 51);
        assert!(view.warnings[0].text.contains("build-01.litematic"));
        assert!(view.warnings[49].text.contains("build-50.litematic"));
        assert!(view.warnings[50].text.contains("and others"));
    }

    #[test]
    fn review_details_warnings_config_badges_world_sizes_and_cross_instance_retire_pairs() {
        let mut plan = Plan {
            fingerprint: "fp-stage3".into(),
            request: PlanRequest {
                release_channel: Default::default(),
                from: "src".into(),
                to: Destination::Existing("dst".into()),
                target_version: Some(McVersion {
                    release: "1.20.1".into(),
                    data_version: Some(3465),
                }),
                conflict_policy: ConflictPolicy::Overwrite,
                include: vec![
                    Category::Worlds,
                    Category::ModConfigs,
                    Category::Options,
                    Category::Mods,
                ],
                mod_selection: None,
                server_remap: Default::default(),
            },
            actions: vec![
                Action {
                    id: "Worlds:saves/Survival".into(),
                    kind: ActionKind::Copy,
                    source: "saves/Survival".into(),
                    destination: "saves/Survival".into(),
                    category: Category::Worlds,
                    size_bytes: 120_000_000,
                    selected: true,
                },
                Action {
                    id: "ModConfigs:config/sodium-options.json".into(),
                    kind: ActionKind::Overwrite,
                    source: "config/sodium-options.json".into(),
                    destination: "config/sodium-options.json".into(),
                    category: Category::ModConfigs,
                    size_bytes: 2048,
                    selected: true,
                },
                Action {
                    id: "Options:options.txt".into(),
                    kind: ActionKind::Copy,
                    source: "options.txt".into(),
                    destination: "options.txt".into(),
                    category: Category::Options,
                    size_bytes: 1024,
                    selected: true,
                },
                Action {
                    id: "mod:sodium-0.5.11.jar".into(),
                    kind: ActionKind::Copy,
                    source: "mods/sodium-0.5.11.jar".into(),
                    destination: "mods/sodium-0.5.11.jar".into(),
                    category: Category::Mods,
                    size_bytes: 900_000,
                    selected: true,
                },
                Action {
                    id: "retire:sodium-0.5.11.jar".into(),
                    kind: ActionKind::Delete,
                    source: PathBuf::new(),
                    destination: "mods/sodium-0.4.0.jar".into(),
                    category: Category::Mods,
                    size_bytes: 0,
                    selected: true,
                },
            ],
            warnings: vec![
                Warning::Downgrade {
                    from: McVersion {
                        release: "1.21.4".into(),
                        data_version: Some(4189),
                    },
                    to: McVersion {
                        release: "1.20.1".into(),
                        data_version: Some(3465),
                    },
                },
                Warning::ReviewCompatibility {
                    category: Category::Worlds,
                    entry: Some("Survival".into()),
                },
                Warning::ReviewCompatibility {
                    category: Category::ModConfigs,
                    entry: Some("sodium-options.json".into()),
                },
                Warning::ReviewCompatibility {
                    category: Category::Options,
                    entry: None,
                },
            ],
        };

        assert!(valid(&plan));
        let view = build(&plan, &[], &[], &[]);
        assert!(view.has_worlds);
        assert!(!view.inplace_mods);
        assert_eq!(view.actions.len(), 4);
        assert_eq!(view.count, 4);
        assert_eq!(view.replacements, 2);
        assert!(view
            .confirm_summary
            .contains("Old files are backed up first and can be restored with Undo."));

        assert!(view.warnings[0].urgent);
        assert!(view.warnings[0].text.contains("older version"));
        assert!(view.warnings[0].text.contains("corrupt"));
        assert!(view.warnings[1].text.contains("Survival"));
        assert!(view.warnings[2].text.contains("sodium-options.json"));
        assert!(view.warnings[3].text.contains("Options"));

        assert!(view.actions[0].prominent_size);
        assert_eq!(view.actions[0].badge_text, "");
        assert_eq!(view.actions[1].badge_text, "check manually");
        assert!(view.actions[1].badge_tooltip.contains("mod IDs"));
        assert!(!view.actions[2].prominent_size);
        assert!(view.actions[3].replaces);

        // Toggling the cross-instance mod copy toggles its paired Delete together.
        toggle(&mut plan, "mod:sodium-0.5.11.jar");
        assert!(!plan.actions[3].selected);
        assert!(!plan.actions[4].selected);

        // Mismatched or orphaned Delete is rejected as unsafe.
        let mut orphaned = plan.clone();
        orphaned.actions[4].selected = true;
        assert!(!valid(&orphaned));

        let mut wrong_id = plan;
        wrong_id.actions[4].id = "retire:other.jar".into();
        assert!(!valid(&wrong_id));
    }
}
