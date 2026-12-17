mod backups;
mod controller;
mod errors;
mod migration;
mod result;
mod review;
mod run;

use std::sync::Arc;

use engine::{Engine, RealEngine};
use slint::{ComponentHandle, ModelRc, SharedString, VecModel, Weak};

use crate::controller::{
    AddFolderDialogView, AppController, ConfirmMetadataDialogView, ControllerCommand,
    InstancesView, ModsView, UiSink, UiUpdate,
};

slint::slint! {
    #[edition = "1.19"]
    export { MainWindow } from "../ui/app.slint";
    export { Theme } from "../ui/theme.slint";
    export { SnapshotRow, ReportView, RunView, ReviewAction, ReviewWarning, MigrationDraft, RemapRow, CategoryItem, Screen, InstanceItem, ModStatusKind, ModRow } from "../ui/types.slint";
}

struct SlintUiSink {
    window: Weak<MainWindow>,
}

impl UiSink for SlintUiSink {
    fn dispatch(&self, update: UiUpdate) {
        let _ = self.window.upgrade_in_event_loop(move |ui| match update {
            UiUpdate::Theme(index) => ui.global::<Theme>().set_choice(index),
            UiUpdate::Notice(message) => ui.set_settings_notice(message.into()),
            UiUpdate::ScreenChanged(screen) => ui.set_current_screen(screen),
            UiUpdate::StartupNotice(show) => ui.set_startup_notice(show),
            UiUpdate::Error(message) => {
                ui.set_error_message(message.unwrap_or_default().into());
            }
            UiUpdate::ErrorDetails(details) => {
                ui.set_error_details(details.unwrap_or_default().into());
            }
            UiUpdate::Instances(view) => apply_instances_view(&ui, view),
            UiUpdate::Review(view) => review::apply(&ui, view),
            UiUpdate::Parent(path, ready) => {
                ui.set_parent_path(path.into());
                ui.set_parent_ready(ready)
            }
            UiUpdate::Protected(id) => ui.set_protected_id(id.into()),
            UiUpdate::Result(view) => {
                ui.set_recoverable(false);
                ui.set_report_undo_path("".into());
                ui.set_result(*view)
            }
            UiUpdate::Listing(id) => {
                ui.set_snapshot_request(id.to_string().into());
                ui.set_listing(true);
            }
            UiUpdate::Snapshots(id, rows) => {
                // Ignore an older listing if a refresh or data source switch overtook it.
                if ui.get_snapshot_request().as_str() == id.to_string() {
                    let snapshot = ui.get_result().snapshot;
                    let row = rows.iter().find(|row| row.id == snapshot);
                    ui.set_recoverable(row.is_some_and(|row| row.can_undo && !row.path.is_empty()));
                    ui.set_report_created(row.is_some_and(|row| row.created_new_instance));
                    ui.set_report_undo_path(row.map(|row| row.path.clone()).unwrap_or_default());
                    ui.set_snapshots(ModelRc::new(VecModel::from(rows)));
                    ui.set_listing(false);
                }
            }
            UiUpdate::Progress(view) => ui.set_run_view(view),
            UiUpdate::Executing(busy) => ui.set_executing(busy),
            UiUpdate::Planning(busy) => ui.set_planning(busy),
            UiUpdate::Mods(view) => apply_mods_view(&ui, view),
            UiUpdate::MigratePrefill {
                source_index,
                target_version,
            } => migration::prefill_mods(&ui, source_index, &target_version),
            UiUpdate::MigrateDetect(view) => migration::apply_detect(&ui, view),
            UiUpdate::AddFolderDialog(view) => apply_add_folder_dialog(&ui, view),
            UiUpdate::ConfirmMetadataDialog(view) => apply_confirm_metadata_dialog(&ui, view),
        });
    }
}

fn apply_confirm_metadata_dialog(ui: &MainWindow, view: ConfirmMetadataDialogView) {
    ui.set_confirm_meta_open(view.open);
    ui.set_confirm_meta_instance_name(view.instance_name.into());
    if view.open && view.error.is_none() {
        ui.set_confirm_meta_loader(view.default_loader.into());
        ui.set_confirm_meta_version(view.default_version.into());
    }
    ui.set_confirm_meta_error(view.error.unwrap_or_default().into());
}

fn apply_add_folder_dialog(ui: &MainWindow, view: AddFolderDialogView) {
    ui.set_add_folder_open(view.open);
    ui.set_add_folder_label(view.folder_label.into());
    if view.open && view.error.is_none() {
        ui.set_add_folder_name(view.default_name.into());
        ui.set_add_folder_loader("Fabric".into());
        ui.set_add_folder_version("".into());
    }
    ui.set_add_folder_error(view.error.unwrap_or_default().into());
}

fn apply_instances_view(ui: &MainWindow, view: InstancesView) {
    let items: Vec<InstanceItem> = view
        .items
        .into_iter()
        .map(|item| InstanceItem {
            id: item.id.into(),
            name: item.name.into(),
            version: item.version.into(),
            loader: item.loader.into(),
            launcher: item.launcher.into(),
            selected: item.selected,
            removable: item.removable,
            missing: item.missing,
            unresolved_metadata: item.unresolved_metadata,
        })
        .collect();
    migration::set_choices(ui, &items);
    ui.set_instances(ModelRc::new(VecModel::from(items)));
    ui.set_instances_loading(view.loading);
    ui.set_instances_error(view.error.unwrap_or_default().into());
    ui.set_instances_error_details(view.error_details.unwrap_or_default().into());
    ui.set_has_current_instance(view.has_current);
    ui.set_current_instance_name(view.current_name.into());
    ui.set_current_instance_meta(view.current_meta.into());
}

fn apply_mods_view(ui: &MainWindow, view: ModsView) {
    let target_versions: Vec<SharedString> =
        view.target_versions.into_iter().map(Into::into).collect();
    let rows: Vec<ModRow> = view
        .rows
        .into_iter()
        .map(|row| ModRow {
            id: row.id.into(),
            name: row.info.name.into(),
            file_name: row.info.file_name.into(),
            installed: row.info.installed.into(),
            status_text: row.status_text.into(),
            status_kind: row.status_kind,
            status_tooltip: row.status_tooltip.into(),
            alternatives: row.alternatives.into(),
            checked: row.checked,
            unreadable: row.unreadable,
        })
        .collect();
    ui.set_has_current_instance(view.has_current_instance);
    ui.set_current_instance_unresolved(view.current_instance_unresolved);
    ui.set_current_instance_id(view.current_instance_id.into());
    ui.set_current_instance_name(view.current_instance_name.into());
    ui.set_current_instance_meta(view.current_instance_meta.into());
    ui.set_target_versions(ModelRc::new(VecModel::from(target_versions.clone())));
    if let Some(first_version) = target_versions.first() {
        if ui.get_migrate_target_version().is_empty() {
            ui.set_migrate_target_version(first_version.clone());
        }
        if ui.get_migrate_instance_version().is_empty() {
            ui.set_migrate_instance_version(first_version.clone());
        }
    }
    ui.set_target_version(view.target_version.into());
    ui.set_release_channel(view.release_channel);
    ui.set_mods_include_snapshots(view.include_snapshots);
    ui.set_mods_versions_offline_note(view.versions_offline_note.into());
    ui.set_mods_have_alternatives(view.has_alternatives);
    ui.set_mods(ModelRc::new(VecModel::from(rows)));
    ui.set_mods_loading(view.loading);
    ui.set_mods_error(view.error.unwrap_or_default().into());
    ui.set_mods_error_details(view.error_details.unwrap_or_default().into());
    ui.set_mods_file_errors_summary(view.file_errors_summary.into());
    ui.set_mods_summary_line(view.summary_line.into());
    ui.set_mods_hash_notice_open(view.hash_notice_open);
    ui.set_mods_selected_count(view.selected_count);
    ui.set_can_update(view.can_update);
    ui.set_mods_target_differs(view.target_differs);
    ui.set_mods_updatable_count(view.updatable_count);
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let window = MainWindow::new()?;
    let engine: Arc<dyn Engine> = Arc::new(RealEngine::new(Vec::new())?);
    let sink = Arc::new(SlintUiSink {
        window: window.as_weak(),
    });
    let controller = Arc::new(AppController::new(engine, sink)?);

    {
        let controller = Arc::clone(&controller);
        window.on_navigate(move |screen| {
            controller.send(ControllerCommand::Navigate(screen));
        });
    }

    {
        let controller = Arc::clone(&controller);
        window.on_dismiss_error(move || {
            controller.send(ControllerCommand::DismissError);
        });
    }

    {
        let controller = Arc::clone(&controller);
        window.on_dismiss_startup_notice(move || {
            controller.send(ControllerCommand::DismissStartupNotice);
        });
    }

    {
        let controller = Arc::clone(&controller);
        window.on_save_error_details(move |details| {
            controller.send(ControllerCommand::SaveErrorDetails(details.to_string()));
        });
    }

    {
        let controller = Arc::clone(&controller);
        window.on_refresh_instances(move || {
            controller.send(ControllerCommand::LoadInstances);
        });
    }

    {
        let controller = Arc::clone(&controller);
        window.on_cancel_instances_load(move || {
            controller.send(ControllerCommand::CancelInstancesLoad);
        });
    }

    {
        let controller = Arc::clone(&controller);
        window.on_select_instance(move |id| {
            controller.send(ControllerCommand::SelectInstance(id.to_string()));
        });
    }

    {
        let controller = Arc::clone(&controller);
        window.on_begin_add_folder(move || {
            controller.send(ControllerCommand::BeginAddFolder);
        });
    }

    {
        let controller = Arc::clone(&controller);
        window.on_confirm_add_folder(move |name, loader, version| {
            controller.send(ControllerCommand::ConfirmAddFolder {
                name: name.to_string(),
                loader: loader.to_string(),
                version: version.to_string(),
            });
        });
    }

    {
        let controller = Arc::clone(&controller);
        window.on_cancel_add_folder(move || {
            controller.send(ControllerCommand::CancelAddFolder);
        });
    }

    {
        let controller = Arc::clone(&controller);
        window.on_remove_instance(move |id| {
            controller.send(ControllerCommand::RemoveInstance(id.to_string()));
        });
    }

    {
        let controller = Arc::clone(&controller);
        window.on_open_metadata_confirm(move |id| {
            controller.send(ControllerCommand::OpenMetadataConfirm(id.to_string()));
        });
    }

    {
        let controller = Arc::clone(&controller);
        window.on_confirm_metadata(move |loader, version| {
            controller.send(ControllerCommand::ConfirmMetadata {
                loader: loader.to_string(),
                version: version.to_string(),
            });
        });
    }

    {
        let controller = Arc::clone(&controller);
        window.on_cancel_metadata_confirm(move || {
            controller.send(ControllerCommand::CancelMetadataConfirm);
        });
    }

    {
        let controller = Arc::clone(&controller);
        window.on_select_target_version(move |ver| {
            controller.send(ControllerCommand::SelectTargetVersion(ver.to_string()));
        });
    }

    {
        let controller = Arc::clone(&controller);
        window.on_toggle_include_snapshots(move |include| {
            controller.send(ControllerCommand::SetIncludeSnapshots(include));
        });
    }

    {
        let controller = Arc::clone(&controller);
        window.on_set_release_channel(move |channel| {
            controller.send(ControllerCommand::SetReleaseChannel(channel))
        });
    }

    {
        let controller = Arc::clone(&controller);
        window.on_refresh_mods(move || {
            controller.send(ControllerCommand::RefreshMods);
        });
    }

    {
        let controller = Arc::clone(&controller);
        window.on_cancel_mods_check(move || {
            controller.send(ControllerCommand::CancelModsCheck);
        });
    }

    {
        let controller = Arc::clone(&controller);
        window.on_dismiss_file_errors(move || {
            controller.send(ControllerCommand::DismissFileErrors);
        });
    }

    {
        let controller = Arc::clone(&controller);
        window.on_accept_hash_notice(move || {
            controller.send(ControllerCommand::AcceptModrinthHashNotice);
        });
    }

    {
        let controller = Arc::clone(&controller);
        window.on_cancel_hash_notice(move || {
            controller.send(ControllerCommand::CancelModrinthHashNotice);
        });
    }

    {
        let controller = Arc::clone(&controller);
        window.on_select_all_updatable(move || {
            controller.send(ControllerCommand::SelectAllUpdatableMods);
        });
    }

    {
        let controller = Arc::clone(&controller);
        window.on_select_no_mods(move || {
            controller.send(ControllerCommand::SelectNoMods);
        });
    }

    {
        let controller = Arc::clone(&controller);
        window.on_toggle_mod(move |id| {
            controller.send(ControllerCommand::ToggleMod(id.to_string()));
        });
    }

    let worker = Arc::clone(&controller);
    let list_worker = Arc::clone(&controller);
    window.on_refresh_snapshots(move || list_worker.send(ControllerCommand::RefreshSnapshots));
    let undo_worker = Arc::clone(&controller);
    window.on_undo(move |id, path, closed| {
        undo_worker.send(ControllerCommand::Undo(
            id.to_string(),
            path.to_string(),
            closed,
        ))
    });
    let delete = controller.clone();
    window.on_delete_backup(move |id, path, force, closed| {
        delete.send(ControllerCommand::DeleteBackup(
            id.to_string(),
            path.to_string(),
            force,
            closed,
        ))
    });
    let picker = controller.clone();
    window.on_choose_parent(move || picker.send(ControllerCommand::ChooseParent));
    let updater = Arc::clone(&controller);
    window.on_update_selected(move || updater.send(ControllerCommand::UpdateSelected));
    let migrator = Arc::clone(&controller);
    window.on_migrate_mods(move || migrator.send(ControllerCommand::MigrateModsToNewInstance));
    window.on_cancel_run(move || worker.send(ControllerCommand::CancelRun));
    review::connect(&window, Arc::clone(&controller));
    migration::connect(&window, Arc::clone(&controller));
    let worker = Arc::clone(&controller);
    window.on_set_theme(move |index| worker.send(ControllerCommand::SetTheme(index)));
    let worker = Arc::clone(&controller);
    window.on_reset_settings(move || worker.send(ControllerCommand::ResetSettings));

    window.run()?;
    drop(controller);
    Ok(())
}
