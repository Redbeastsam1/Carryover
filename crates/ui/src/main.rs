mod controller;

use std::sync::Arc;

use engine::{Engine, MockEngine};
use slint::{ComponentHandle, ModelRc, VecModel, Weak};

use crate::controller::{AppController, ControllerCommand, InstancesView, UiSink, UiUpdate};

slint::slint! {
    #[edition = "1.19"]
    export { MainWindow } from "../ui/app.slint";
    export { Screen, InstanceItem } from "../ui/types.slint";
}

struct SlintUiSink {
    window: Weak<MainWindow>,
}

impl UiSink for SlintUiSink {
    fn dispatch(&self, update: UiUpdate) {
        let _ = self.window.upgrade_in_event_loop(move |ui| match update {
            UiUpdate::ScreenChanged(screen) => ui.set_current_screen(screen),
            UiUpdate::Error(message) => {
                ui.set_error_message(message.unwrap_or_default().into());
            }
            UiUpdate::Instances(view) => apply_instances_view(&ui, view),
        });
    }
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
        })
        .collect();
    ui.set_instances(ModelRc::new(VecModel::from(items)));
    ui.set_instances_loading(view.loading);
    ui.set_instances_error(view.error.unwrap_or_default().into());
    ui.set_current_instance_name(view.current_name.into());
    ui.set_current_instance_meta(view.current_meta.into());
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let window = MainWindow::new()?;
    let engine: Arc<dyn Engine> = Arc::new(MockEngine::default());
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

    controller.send(ControllerCommand::LoadInstances);

    window.run()?;
    drop(controller);
    Ok(())
}
