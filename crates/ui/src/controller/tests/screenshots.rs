//! Opt-in Wayland visual check. Keep Carryover focused while Spectacle captures it.
//! CARRYOVER_SHOTS=/absolute/empty/dir cargo test -p ui capture_demo -- --ignored
use super::*;
use crate::{MainWindow, SlintUiSink, Theme};
use slint::ComponentHandle;
use std::{process::Command, time::Duration};

fn capture(window: &MainWindow, screen: &str) {
    let dir = PathBuf::from(std::env::var_os("CARRYOVER_SHOTS").expect("Set CARRYOVER_SHOTS"));
    for (choice, theme) in [(1, "light"), (2, "dark")] {
        let path = dir.join(format!("{screen}-{theme}.png"));
        assert!(path.is_absolute() && !path.exists());
        window.global::<Theme>().set_choice(choice);
        let output = path.clone();
        slint::Timer::single_shot(Duration::from_millis(950), move || {
            let _ = Command::new("spectacle")
                .args(["-a", "-b", "-n", "-e", "-S", "-o"])
                .arg(output)
                .status();
            slint::quit_event_loop().unwrap();
        });
        slint::run_event_loop_until_quit().unwrap();
        assert!(path.is_file());
    }
}

#[tokio::test]
#[ignore = "Requires a Wayland session and Spectacle"]
async fn capture_demo() {
    use Category::*;
    let ui = MainWindow::new().unwrap();
    let sink = Arc::new(SlintUiSink {
        window: ui.as_weak(),
    });
    let engine = MockEngine::failing_action("prism/vanilla/shaderpacks/Sun.zip");
    let (mut state, mut rx) = test_state(Arc::new(engine), sink, Arc::new(Vec::new));
    ui.show().unwrap();
    state.handle_command(ControllerCommand::LoadInstances);
    drain_all(&mut state, &mut rx).await;
    state.handle_command(ControllerCommand::SelectInstance("prism".into()));
    drain_all(&mut state, &mut rx).await;
    for (policy, categories, screen) in [
        (
            0,
            vec![
                Worlds,
                Servers,
                Options,
                ResourcePacks,
                ShaderPacks,
                Screenshots,
            ],
            "report-failure",
        ),
        (
            2,
            vec![Worlds, Servers, Options, ResourcePacks],
            "report-renamed",
        ),
    ] {
        state.handle_command(ControllerCommand::Plan(
            MigrationDraft {
                source: "prism".into(),
                destination: "vanilla".into(),
                policy,
                ..Default::default()
            },
            categories,
        ));
        drain_all(&mut state, &mut rx).await;
        state.handle_command(ControllerCommand::Execute(true, false));
        // The current-thread runtime pauses at this event while Slint renders both themes.
        if policy == 0 {
            while state.run.view().percent < 55 {
                let (id, event) = poll_next_event(&mut state).await.unwrap();
                state.handle_event(id, event.unwrap());
            }
            capture(&ui, "progress");
        }
        drain_all(&mut state, &mut rx).await;
        capture(&ui, screen);
    }
    state.handle_command(ControllerCommand::Navigate(Screen::Backups));
    while let Some((id, event)) = poll_next_event(&mut state).await {
        let mut event = event.unwrap();
        if let Event::Snapshots(rows) = &mut event {
            // MockEngine supplies one restorable snapshot. Exercise the disabled state too.
            let mut older = rows[0].clone();
            older.id = "mock-backup-previous".into();
            older.name = "prism".into();
            older.created_at_unix_secs -= 86400;
            older.failed_count = 1;
            older.can_undo = false;
            rows.push(older);
        }
        state.handle_event(id, event);
    }
    capture(&ui, "backups");
    ui.hide().unwrap();
}
