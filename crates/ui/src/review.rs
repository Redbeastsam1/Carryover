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
    pub actions: Vec<ReviewAction>,
    pub warnings: Vec<ReviewWarning>,
    pub route: String,
    pub count: i32,
    pub size: String,
    pub replacements: i32,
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

fn warning(w: &Warning, plan: &Plan) -> ReviewWarning {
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
                "Moving from Minecraft {} to {} may damage newer worlds. Check compatibility before continuing.",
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
        Warning::ReviewCompatibility { category: c } => (
            format!("Check compatibility with the destination version and loader for {}.", category(*c)),
            false,
        ),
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

pub fn build(plan: &Plan, stream: &[Warning], instances: &[Instance]) -> Review {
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
        .map(|w| warning(w, plan))
        .collect();
    let mut actions = Vec::new();
    let mut count = 0;
    let mut bytes = 0u128;
    let mut replacements = 0;
    // Group only the projection. Execute receives the original engine order.
    let mut groups = HashSet::new();
    for c in plan
        .actions
        .iter()
        .map(|a| a.category)
        .filter(|c| groups.insert(*c))
    {
        for (index, a) in plan.actions.iter().filter(|a| a.category == c).enumerate() {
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
            let replaces = matches!(a.kind, ActionKind::Overwrite | ActionKind::Delete);
            if a.selected {
                count += 1;
                bytes += u128::from(a.size_bytes);
                replacements += i32::from(replaces);
            }
            actions.push(ReviewAction {
                group: if index == 0 {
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
                size: size(a.size_bytes.into()).into(),
            });
        }
    }
    Review {
        actions,
        warnings,
        count,
        size: size(bytes),
        replacements,
        route: format!("{} → {to}", name(&plan.request.from)),
    }
}

pub fn apply(ui: &MainWindow, view: Option<Box<Review>>) {
    ui.set_reviewing(view.is_some());
    if let Some(v) = view {
        ui.set_review_actions(ModelRc::new(VecModel::from(v.actions)));
        ui.set_review_warnings(ModelRc::new(VecModel::from(v.warnings)));
        ui.set_review_count(v.count);
        ui.set_review_size(v.size.into());
        ui.set_review_route(v.route.into());
        ui.set_replacements(v.replacements);
    }
}

pub fn connect(ui: &MainWindow, controller: Arc<AppController>) {
    let c = controller.clone();
    ui.on_toggle_action(move |id| c.send(ControllerCommand::ToggleAction(id.to_string())));
    let c = controller.clone();
    ui.on_edit_migration(move || c.send(ControllerCommand::EditMigration));
    ui.on_execute_plan(move |keep_going| controller.send(ControllerCommand::Execute(keep_going)));
}
