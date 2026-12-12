mod controller;

use std::sync::Arc;

use engine::{Engine, MockEngine};
use slint::{ComponentHandle, Weak};

use crate::controller::{AppController, ControllerCommand, UiSink, UiUpdate};

slint::slint! {
    #[edition = "1.19"]
    export { MainWindow, Screen } from "../ui/app.slint";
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
        });
    }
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

    window.run()?;
    drop(controller);
    Ok(())
}
