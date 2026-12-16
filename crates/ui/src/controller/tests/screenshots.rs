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
    let (mut state, mut rx) = test_state_mock(Arc::new(engine), sink, Arc::new(Vec::new));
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
            Vec::new(),
        ));
        drain_all(&mut state, &mut rx).await;
        let rev = state.review_revision;
        state.handle_command(ControllerCommand::Execute(true, true, rev));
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

#[tokio::test]
#[ignore = "Requires a Wayland session and Spectacle"]
async fn capture_phase0() {
    use carryover_types::{Action, ActionKind};

    struct ShotEngine {
        inst: Instance,
    }

    impl Engine for ShotEngine {
        fn submit(&self, command: EngineCommand) -> mpsc::Receiver<Event> {
            let (tx, rx) = mpsc::channel(16);
            match command {
                EngineCommand::Instances => {
                    let _ = tx.try_send(Event::Instances(vec![self.inst.clone()]));
                    let _ = tx.try_send(Event::Completed);
                }
                EngineCommand::CheckModUpdates { .. } => {
                    let _ = tx.try_send(Event::Mods(vec![
                        ModInfo {
                            id: "sodium".into(),
                            name: "Sodium".into(),
                            installed: "0.5.11".into(),
                            file_name: "sodium-0.5.11.jar".into(),
                            project_id: Some("AANobbMI".into()),
                            installed_version_id: Some("old".into()),
                            status: UpdateStatus::Available {
                                version: "mc1.21.1-0.6.0".into(),
                                version_id: "new".into(),
                                file_name: "sodium-0.6.0.jar".into(),
                                url: "https://example.invalid/sodium-0.6.0.jar".into(),
                                sha512: "a".repeat(128),
                            },
                        },
                        ModInfo {
                            id: "iris".into(),
                            name: "Iris Shaders".into(),
                            installed: "1.7.5".into(),
                            file_name: "iris-1.7.5.jar".into(),
                            project_id: Some("YL57xq9U".into()),
                            installed_version_id: Some("cur".into()),
                            status: UpdateStatus::Current,
                        },
                        ModInfo {
                            id: "local".into(),
                            name: "Custom Tweaks".into(),
                            installed: "1.0.0".into(),
                            file_name: "custom-tweaks.jar".into(),
                            project_id: None,
                            installed_version_id: None,
                            status: UpdateStatus::Unknown,
                        },
                    ]));
                    let _ = tx.try_send(Event::Completed);
                }
                EngineCommand::Plan(request) => {
                    let _ = tx.try_send(Event::PlanReady(Plan {
                        fingerprint: "fp-shot".into(),
                        request,
                        actions: vec![
                            Action {
                                id: "mod:sodium-0.5.11.jar".into(),
                                category: Category::Mods,
                                kind: ActionKind::Download {
                                    project_id: "AANobbMI".into(),
                                    version_id: "new".into(),
                                    sha: "a".repeat(128),
                                    url: "https://example.invalid/sodium-0.6.0.jar".into(),
                                },
                                source: PathBuf::from("mods/sodium-0.5.11.jar"),
                                destination: PathBuf::from("mods/sodium-0.6.0.jar"),
                                size_bytes: 2_457_600,
                                selected: true,
                            },
                            Action {
                                id: "retire:sodium-0.5.11.jar".into(),
                                category: Category::Mods,
                                kind: ActionKind::Delete,
                                source: PathBuf::new(),
                                destination: PathBuf::from("mods/sodium-0.5.11.jar"),
                                size_bytes: 0,
                                selected: true,
                            },
                        ],
                        warnings: vec![Warning::MissingDependency {
                            mod_name: "Sodium".into(),
                            dependency: "Fabric API".into(),
                        }],
                    }));
                    let _ = tx.try_send(Event::Completed);
                }
                EngineCommand::ListSnapshots => {
                    let _ = tx.try_send(Event::Snapshots(vec![SnapshotInfo {
                        destination_root: None,
                        created_new_instance: false,
                        id: "20261213-102000-pack".into(),
                        name: self.inst.name.clone(),
                        created_at_unix_secs: 1_765_601_200,
                        completed_count: 2,
                        failed_count: 0,
                        backup_bytes: 2_300_000,
                        written_bytes: 2_457_600,
                        can_undo: true,
                    }]));
                    let _ = tx.try_send(Event::Completed);
                }
                _ => {
                    let _ = tx.try_send(Event::Completed);
                }
            }
            rx
        }
    }

    let tmp = tempfile::tempdir().unwrap();
    let inst_dir = tmp.path().join("Fabric-1.21.1");
    let mods_dir = inst_dir.join("mods");
    let parent_dir = tmp.path().join("NewInstances");
    std::fs::create_dir_all(&mods_dir).unwrap();
    std::fs::create_dir_all(&parent_dir).unwrap();

    let inst = Instance {
        id: "fabric-pack".into(),
        name: "Fabric 1.21.1".into(),
        root: inst_dir.clone(),
        launcher: Launcher::Folder,
        version: McVersion {
            release: "1.21.1".into(),
            data_version: None,
        },
        loader: Loader::Fabric,
    };

    let ui = MainWindow::new().unwrap();
    let sink = Arc::new(SlintUiSink {
        window: ui.as_weak(),
    });
    let inst_disc = inst.clone();
    let (mut state, mut disc_rx) = test_state(
        Arc::new(RealEngine::new(Vec::new()).unwrap()),
        sink.clone(),
        Arc::new(move || vec![inst_disc.clone()]),
    );
    ui.show().unwrap();

    state.handle_command(ControllerCommand::LoadInstances);
    drain_all(&mut state, &mut disc_rx).await;

    state.handle_command(ControllerCommand::ChooseParent);
    state.handle_command(ControllerCommand::PickedFolder(Some(parent_dir)));
    drain_all(&mut state, &mut disc_rx).await;

    let shot_engine = Arc::new(ShotEngine { inst: inst.clone() });
    state.swap_engine(shot_engine.clone());

    state.handle_command(ControllerCommand::Navigate(Screen::Settings));
    capture(&ui, "phase0-settings");

    state.handle_command(ControllerCommand::Navigate(Screen::Mods));
    state.handle_command(ControllerCommand::SelectInstance(inst.id.clone()));
    state.handle_command(ControllerCommand::AcceptModrinthHashNotice);
    drain_all(&mut state, &mut disc_rx).await;
    capture(&ui, "phase0-mods");

    state.handle_command(ControllerCommand::UpdateSelected);
    drain_all(&mut state, &mut disc_rx).await;
    capture(&ui, "phase0-review");

    ui.set_confirm_run(true);
    capture(&ui, "phase0-safety-gate");
    ui.set_confirm_run(false);

    // Render cancelled mod-update report showing the two-versions warning and Undo (recommended).
    let plan = state.plan.take().unwrap();
    state.clear_review();
    let (exec_tx, exec_rx) = mpsc::channel(8);
    let exec_id = state.next_op_id;
    state.next_op_id += 1;
    state.run = Run::migration(&plan);
    state.run_engine = Some(shot_engine);
    state.executing = Some(exec_id);
    state.active_receivers.insert(
        exec_id,
        ActiveOperation {
            kind: OpKind::Execute,
            rx: exec_rx,
        },
    );
    state.handle_command(ControllerCommand::CancelRun);
    exec_tx
        .send(Event::Started {
            operation_id: "op-shot".into(),
            total_actions: 2,
            total_bytes: 2_457_600,
        })
        .await
        .unwrap();
    exec_tx
        .send(Event::Report(Report {
            completed: vec!["mod:sodium-0.5.11.jar".into()],
            failed: vec![],
            snapshot_id: Some("20261213-102000-pack".into()),
            resolved_destinations: Default::default(),
        }))
        .await
        .unwrap();
    exec_tx
        .send(Event::Error(EngineError::Failed("cancelled".into())))
        .await
        .unwrap();
    drop(exec_tx);
    drain_all(&mut state, &mut disc_rx).await;
    capture(&ui, "phase0-report-duplicate");

    state.handle_command(ControllerCommand::Navigate(Screen::Backups));
    drain_all(&mut state, &mut disc_rx).await;
    capture(&ui, "phase0-backups");

    ui.hide().unwrap();
}

#[tokio::test]
#[ignore = "Requires a Wayland session and Spectacle"]
async fn capture_phase1() {
    use std::sync::Mutex;

    struct Phase1ShotEngine {
        inst: Instance,
        offline: Mutex<bool>,
    }

    impl Engine for Phase1ShotEngine {
        fn submit(&self, command: EngineCommand) -> mpsc::Receiver<Event> {
            let (tx, rx) = mpsc::channel(8);
            match command {
                EngineCommand::Instances => {
                    let _ = tx.try_send(Event::Instances(vec![self.inst.clone()]));
                    let _ = tx.try_send(Event::Completed);
                }
                EngineCommand::ListMinecraftVersions => {
                    if *self.offline.lock().unwrap() {
                        let _ = tx.try_send(Event::Error(EngineError::Failed("offline".into())));
                    } else {
                        let _ = tx.try_send(Event::MinecraftVersions(vec![
                            MinecraftVersionInfo {
                                version: McVersion {
                                    release: "25w02a".into(),
                                    data_version: None,
                                },
                                kind: VersionKind::Snapshot,
                            },
                            MinecraftVersionInfo {
                                version: McVersion {
                                    release: "1.21.4".into(),
                                    data_version: Some(4189),
                                },
                                kind: VersionKind::Release,
                            },
                            MinecraftVersionInfo {
                                version: McVersion {
                                    release: "1.21.1".into(),
                                    data_version: Some(3955),
                                },
                                kind: VersionKind::Release,
                            },
                        ]));
                        let _ = tx.try_send(Event::Completed);
                    }
                }
                EngineCommand::CheckModUpdates { .. } => {
                    let _ = tx.try_send(Event::Mods(vec![ModInfo {
                        id: "sodium".into(),
                        name: "Sodium".into(),
                        installed: "0.5.11".into(),
                        file_name: "sodium-0.5.11.jar".into(),
                        project_id: Some("AANobbMI".into()),
                        installed_version_id: Some("old".into()),
                        status: UpdateStatus::Available {
                            version: "mc1.21.1-0.6.0".into(),
                            version_id: "new".into(),
                            file_name: "sodium-0.6.0.jar".into(),
                            url: "https://example.invalid/sodium-0.6.0.jar".into(),
                            sha512: "a".repeat(128),
                        },
                    }]));
                    let _ = tx.try_send(Event::Completed);
                }
                _ => {
                    let _ = tx.try_send(Event::Completed);
                }
            }
            rx
        }
    }

    let ui = MainWindow::new().unwrap();
    let sink = Arc::new(SlintUiSink {
        window: ui.as_weak(),
    });

    // Part A: first-run empty states across Home, Mods, Migrate, Backups, and clean Settings.
    let (mut empty_state, mut empty_disc_rx) = test_state(
        Arc::new(RealEngine::new(Vec::new()).unwrap()),
        sink.clone(),
        Arc::new(Vec::new),
    );
    ui.show().unwrap();
    empty_state.handle_command(ControllerCommand::LoadInstances);
    drain_all(&mut empty_state, &mut empty_disc_rx).await;
    capture(&ui, "phase1-home-empty");

    empty_state.handle_command(ControllerCommand::Navigate(Screen::Mods));
    capture(&ui, "phase1-mods-empty");

    empty_state.handle_command(ControllerCommand::Navigate(Screen::Migrate));
    capture(&ui, "phase1-migrate-empty");

    empty_state.handle_command(ControllerCommand::Navigate(Screen::Backups));
    drain_all(&mut empty_state, &mut empty_disc_rx).await;
    capture(&ui, "phase1-backups-empty");

    empty_state.handle_command(ControllerCommand::Navigate(Screen::Settings));
    capture(&ui, "phase1-settings");

    // Part B: Mods screen using ListMinecraftVersions with Include snapshots + offline cached banner.
    let tmp = tempfile::tempdir().unwrap();
    let inst_dir = tmp.path().join("Fabric-1.21.1");
    std::fs::create_dir_all(inst_dir.join("mods")).unwrap();
    let inst = Instance {
        id: "fabric-pack".into(),
        name: "Fabric 1.21.1".into(),
        root: inst_dir,
        launcher: Launcher::Folder,
        loader: Loader::Fabric,
        version: McVersion {
            release: "1.21.1".into(),
            data_version: Some(3955),
        },
    };
    let inst_clone = inst.clone();
    let (mut ver_state, mut ver_disc_rx) = test_state(
        Arc::new(RealEngine::new(Vec::new()).unwrap()),
        sink,
        Arc::new(move || vec![inst_clone.clone()]),
    );
    ver_state.handle_command(ControllerCommand::LoadInstances);
    drain_all(&mut ver_state, &mut ver_disc_rx).await;

    let engine = Arc::new(Phase1ShotEngine {
        inst: inst.clone(),
        offline: Mutex::new(false),
    });
    ver_state.swap_engine(engine.clone());
    ver_state.auto_fetch_versions = true;
    ver_state.start_versions_load();
    drain_all(&mut ver_state, &mut ver_disc_rx).await;

    // Trigger offline fallback with cached versions preserved so banner renders alongside versions.
    *engine.offline.lock().unwrap() = true;
    ver_state.start_versions_load();
    drain_all(&mut ver_state, &mut ver_disc_rx).await;
    // Clear the error banner stack so only the inline offline notice + Mods layout show cleanly.
    ver_state.handle_command(ControllerCommand::DismissError);

    ver_state.handle_command(ControllerCommand::Navigate(Screen::Mods));
    ver_state.handle_command(ControllerCommand::SelectInstance(inst.id));
    ver_state.handle_command(ControllerCommand::AcceptModrinthHashNotice);
    drain_all(&mut ver_state, &mut ver_disc_rx).await;
    capture(&ui, "phase1-mods-versions");

    ui.hide().unwrap();
}

#[tokio::test]
#[ignore = "Requires a Wayland session and Spectacle"]
async fn capture_phase2a() {
    use std::sync::Mutex;

    struct DetectShotEngine {
        fail: Mutex<bool>,
    }

    impl Engine for DetectShotEngine {
        fn submit(&self, command: EngineCommand) -> mpsc::Receiver<Event> {
            let (tx, rx) = mpsc::channel(8);
            if matches!(command, EngineCommand::Detect { .. }) {
                if *self.fail.lock().unwrap() {
                    let _ = tx.try_send(Event::Error(EngineError::Failed(
                        "couldn't read instance folder".into(),
                    )));
                } else {
                    let _ = tx.try_send(Event::Detected(vec![
                        DetectedCategory {
                            category: Category::Worlds,
                            entries: 2,
                            files: 48,
                            bytes: 84_500_000,
                        },
                        DetectedCategory {
                            category: Category::Options,
                            entries: 1,
                            files: 1,
                            bytes: 4_200,
                        },
                        DetectedCategory {
                            category: Category::ModConfigs,
                            entries: 6,
                            files: 9,
                            bytes: 128_000,
                        },
                        DetectedCategory {
                            category: Category::ResourcePacks,
                            entries: 1,
                            files: 1,
                            bytes: 12_300_000,
                        },
                        DetectedCategory {
                            category: Category::Xaero,
                            entries: 1,
                            files: 5,
                            bytes: 1_000_000,
                        },
                        DetectedCategory {
                            category: Category::Mods,
                            entries: 14,
                            files: 14,
                            bytes: 18_400_000,
                        },
                    ]));
                    let _ = tx.try_send(Event::Completed);
                }
            } else {
                let _ = tx.try_send(Event::Completed);
            }
            rx
        }
    }

    let tmp = tempfile::tempdir().unwrap();
    let inst_dir = tmp.path().join("Survival");
    let parent_dir = tmp.path().join("NewInstances");
    std::fs::create_dir_all(inst_dir.join("mods")).unwrap();
    std::fs::create_dir_all(&parent_dir).unwrap();
    let inst = Instance {
        id: "survival".into(),
        name: "Survival".into(),
        root: inst_dir,
        launcher: Launcher::Prism,
        loader: Loader::Fabric,
        version: McVersion {
            release: "1.21.1".into(),
            data_version: Some(3955),
        },
    };
    let inst_clone = inst.clone();

    let ui = MainWindow::new().unwrap();
    let sink = Arc::new(SlintUiSink {
        window: ui.as_weak(),
    });
    let (mut state, mut disc_rx) = test_state(
        Arc::new(RealEngine::new(Vec::new()).unwrap()),
        sink,
        Arc::new(move || vec![inst_clone.clone()]),
    );
    ui.show().unwrap();

    state.handle_command(ControllerCommand::LoadInstances);
    drain_all(&mut state, &mut disc_rx).await;
    state.handle_command(ControllerCommand::ChooseParent);
    state.handle_command(ControllerCommand::PickedFolder(Some(parent_dir)));
    drain_all(&mut state, &mut disc_rx).await;

    let engine = Arc::new(DetectShotEngine {
        fail: Mutex::new(false),
    });
    state.swap_engine(engine.clone());

    // 1. Loading state
    state.handle_command(ControllerCommand::Navigate(Screen::Migrate));
    capture(&ui, "phase2a-migrate-loading");

    // 2. Detected breakdown state
    drain_all(&mut state, &mut disc_rx).await;
    capture(&ui, "phase2a-migrate-detected");

    // 3. Error state
    *engine.fail.lock().unwrap() = true;
    state.handle_command(ControllerCommand::RetryDetect);
    drain_all(&mut state, &mut disc_rx).await;
    state.handle_command(ControllerCommand::DismissError);
    capture(&ui, "phase2a-migrate-error");

    ui.hide().unwrap();
}

#[tokio::test]
#[ignore = "Requires a Wayland session and Spectacle"]
async fn capture_phase2b() {
    use carryover_types::{Action, ActionKind, ProgressUnit, Stage};
    use std::sync::Mutex;

    struct Phase2bShotEngine {
        src: Instance,
        dst: Instance,
        exec_tx: Mutex<Option<mpsc::Sender<Event>>>,
    }

    impl Engine for Phase2bShotEngine {
        fn submit(&self, command: EngineCommand) -> mpsc::Receiver<Event> {
            let (tx, rx) = mpsc::channel(16);
            match command {
                EngineCommand::ListMinecraftVersions => {
                    let _ = tx.try_send(Event::MinecraftVersions(vec![
                        MinecraftVersionInfo {
                            version: McVersion {
                                release: "1.21.4".into(),
                                data_version: Some(4189),
                            },
                            kind: VersionKind::Release,
                        },
                        MinecraftVersionInfo {
                            version: McVersion {
                                release: "1.21.1".into(),
                                data_version: Some(3955),
                            },
                            kind: VersionKind::Release,
                        },
                        MinecraftVersionInfo {
                            version: McVersion {
                                release: "1.20.1".into(),
                                data_version: Some(3465),
                            },
                            kind: VersionKind::Release,
                        },
                    ]));
                    let _ = tx.try_send(Event::Completed);
                }
                EngineCommand::Detect { .. } => {
                    let _ = tx.try_send(Event::Detected(vec![
                        DetectedCategory {
                            category: Category::Worlds,
                            entries: 2,
                            files: 54,
                            bytes: 128_400_000,
                        },
                        DetectedCategory {
                            category: Category::Servers,
                            entries: 1,
                            files: 1,
                            bytes: 1_240,
                        },
                        DetectedCategory {
                            category: Category::Options,
                            entries: 1,
                            files: 1,
                            bytes: 4_200,
                        },
                        DetectedCategory {
                            category: Category::ModConfigs,
                            entries: 3,
                            files: 4,
                            bytes: 64_000,
                        },
                        DetectedCategory {
                            category: Category::ResourcePacks,
                            entries: 1,
                            files: 1,
                            bytes: 14_800_000,
                        },
                        DetectedCategory {
                            category: Category::Mods,
                            entries: 12,
                            files: 12,
                            bytes: 16_200_000,
                        },
                    ]));
                    let _ = tx.try_send(Event::Completed);
                }
                EngineCommand::Plan(request) => {
                    let warnings = vec![
                        Warning::Downgrade {
                            from: self.src.version.clone(),
                            to: self.dst.version.clone(),
                        },
                        Warning::ReviewCompatibility {
                            category: Category::Worlds,
                            entry: Some("Survival".into()),
                        },
                        Warning::ReviewCompatibility {
                            category: Category::ModConfigs,
                            entry: Some("sodium-options.json".into()),
                        },
                    ];
                    for w in &warnings {
                        let _ = tx.try_send(Event::Warning(w.clone()));
                    }
                    let _ = tx.try_send(Event::PlanReady(Plan {
                        fingerprint: "fp-shot".into(),
                        request,
                        actions: vec![
                            Action {
                                id: "Worlds:saves/Survival".into(),
                                kind: ActionKind::Copy,
                                source: "saves/Survival".into(),
                                destination: "saves/Survival".into(),
                                category: Category::Worlds,
                                size_bytes: 128_400_000,
                                selected: true,
                            },
                            Action {
                                id: "Options:options.txt".into(),
                                kind: ActionKind::Overwrite,
                                source: "options.txt".into(),
                                destination: "options.txt".into(),
                                category: Category::Options,
                                size_bytes: 4_200,
                                selected: true,
                            },
                            Action {
                                id: "ModConfigs:config/sodium-options.json".into(),
                                kind: ActionKind::Copy,
                                source: "config/sodium-options.json".into(),
                                destination: "config/sodium-options.json".into(),
                                category: Category::ModConfigs,
                                size_bytes: 2_048,
                                selected: true,
                            },
                        ],
                        warnings,
                    }));
                    let _ = tx.try_send(Event::Completed);
                }
                EngineCommand::Execute { .. } => {
                    let _ = tx.try_send(Event::Started {
                        operation_id: "op-shot".into(),
                        total_actions: 3,
                        total_bytes: 128_406_248,
                    });
                    let _ = tx.try_send(Event::Stage(Stage::Execute));
                    let _ = tx.try_send(Event::Progress {
                        action_id: "Worlds:saves/Survival".into(),
                        done: 64_000_000,
                        total: 128_400_000,
                        bytes_done: 64_000_000,
                        unit: ProgressUnit::Bytes,
                    });
                    *self.exec_tx.lock().unwrap() = Some(tx);
                }
                _ => {
                    let _ = tx.try_send(Event::Completed);
                }
            }
            rx
        }
    }

    fn flush_ui() {
        slint::Timer::single_shot(Duration::from_millis(350), || {
            slint::quit_event_loop().unwrap();
        });
        slint::run_event_loop_until_quit().unwrap();
    }

    let tmp = tempfile::tempdir().unwrap();
    let src_dir = tmp.path().join("Survival-1.21.4");
    let dst_dir = tmp.path().join("Archive-1.20.1");
    std::fs::create_dir_all(src_dir.join("mods")).unwrap();
    std::fs::create_dir_all(dst_dir.join("mods")).unwrap();

    let src = Instance {
        id: "src".into(),
        name: "Survival 1.21.4".into(),
        root: src_dir,
        launcher: Launcher::Prism,
        loader: Loader::Fabric,
        version: McVersion {
            release: "1.21.4".into(),
            data_version: Some(4189),
        },
    };
    let dst = Instance {
        id: "dst".into(),
        name: "Archive 1.20.1".into(),
        root: dst_dir,
        launcher: Launcher::Folder,
        loader: Loader::Fabric,
        version: McVersion {
            release: "1.20.1".into(),
            data_version: Some(3465),
        },
    };

    let ui = MainWindow::new().unwrap();
    let sink = Arc::new(SlintUiSink {
        window: ui.as_weak(),
    });
    let disc = vec![src.clone(), dst.clone()];
    let (mut state, mut disc_rx) = test_state(
        Arc::new(RealEngine::new(Vec::new()).unwrap()),
        sink,
        Arc::new(move || disc.clone()),
    );
    ui.show().unwrap();
    flush_ui();
    state.handle_command(ControllerCommand::LoadInstances);
    drain_all(&mut state, &mut disc_rx).await;

    let engine = Arc::new(Phase2bShotEngine {
        src: src.clone(),
        dst: dst.clone(),
        exec_tx: Mutex::new(None),
    });
    state.swap_engine(engine.clone());
    state.auto_fetch_versions = true;
    state.modrinth_hash_notice_accepted = true;
    state.start_versions_load();
    drain_all(&mut state, &mut disc_rx).await;

    // 1. Migrate screen with Stage 3 categories detected + ListMinecraftVersions target selector
    state.handle_command(ControllerCommand::Navigate(Screen::Migrate));
    drain_all(&mut state, &mut disc_rx).await;
    flush_ui();
    ui.set_migrate_dest_index(1);
    ui.set_migrate_target_version("1.20.1".into());
    capture(&ui, "phase2b-migrate-ready");

    // 2. Plan review with Downgrade + entry warnings + config badge + prominent world size + footer
    state.handle_command(ControllerCommand::Plan(
        MigrationDraft {
            source: "src".into(),
            destination: "dst".into(),
            target: "1.20.1".into(),
            policy: 0,
            ..Default::default()
        },
        vec![Category::Worlds, Category::Options, Category::ModConfigs],
        Vec::new(),
    ));
    drain_all(&mut state, &mut disc_rx).await;
    capture(&ui, "phase2b-review");

    // 3. Safety gate with destination path, backup/Undo note, and "Make sure Minecraft is closed"
    ui.set_confirm_run(true);
    capture(&ui, "phase2b-safety-gate");
    ui.set_confirm_run(false);

    // 4. Progress screen Cancel dialog during world copy
    let rev = state.review_revision;
    state.handle_command(ControllerCommand::Execute(false, true, rev));
    if let Some(op_id) = state.executing {
        let pending: Vec<Event> = state
            .active_receivers
            .get_mut(&op_id)
            .map(|op| std::iter::from_fn(|| op.rx.try_recv().ok()).collect())
            .unwrap_or_default();
        for ev in pending {
            state.handle_event(op_id, ev);
        }
    }
    ui.set_confirm_cancel(true);
    capture(&ui, "phase2b-progress-cancel");
    ui.set_confirm_cancel(false);
    *engine.exec_tx.lock().unwrap() = None;

    ui.hide().unwrap();
}

#[tokio::test]
#[ignore = "Requires a Wayland session and Spectacle"]
async fn capture_phase2c() {
    use carryover_types::{FailedAction, FailureKind};
    use slint::Model;

    struct Phase2cShotEngine(Instance);

    impl Engine for Phase2cShotEngine {
        fn submit(&self, command: EngineCommand) -> mpsc::Receiver<Event> {
            let (tx, rx) = mpsc::channel(8);
            match command {
                EngineCommand::Instances => {
                    let _ = tx.try_send(Event::Instances(vec![self.0.clone()]));
                    let _ = tx.try_send(Event::Completed);
                }
                EngineCommand::ListSnapshots => {
                    let _ = tx.try_send(Event::Snapshots(vec![SnapshotInfo {
                        destination_root: None,
                        created_new_instance: false,
                        id: "snap-20261213-unclean".into(),
                        name: "dst".into(),
                        created_at_unix_secs: 1_765_640_000,
                        completed_count: 2,
                        failed_count: 1,
                        backup_bytes: 2_400_000,
                        written_bytes: 1_200_000,
                        can_undo: true,
                    }]));
                    let _ = tx.try_send(Event::Completed);
                }
                EngineCommand::ListMinecraftVersions => {
                    let _ = tx.try_send(Event::MinecraftVersions(vec![MinecraftVersionInfo {
                        version: McVersion {
                            release: "1.21.4".into(),
                            data_version: Some(4189),
                        },
                        kind: VersionKind::Release,
                    }]));
                    let _ = tx.try_send(Event::Completed);
                }
                _ => {
                    let _ = tx.try_send(Event::Completed);
                }
            }
            rx
        }
    }

    fn flush_ui() {
        slint::Timer::single_shot(Duration::from_millis(350), || {
            slint::quit_event_loop().unwrap();
        });
        slint::run_event_loop_until_quit().unwrap();
    }

    let tmp = tempfile::tempdir().unwrap();
    let dst_dir = tmp.path().join("Survival-1.21.4");
    std::fs::create_dir_all(dst_dir.join("mods")).unwrap();
    let dst = Instance {
        id: "dst".into(),
        name: "Survival 1.21.4".into(),
        root: dst_dir.clone(),
        launcher: Launcher::Prism,
        loader: Loader::Fabric,
        version: McVersion {
            release: "1.21.4".into(),
            data_version: Some(4189),
        },
    };
    let prefs_path = tmp.path().join("settings.json");

    let ui = MainWindow::new().unwrap();
    let sink = Arc::new(SlintUiSink {
        window: ui.as_weak(),
    });
    let (mut state, mut disc_rx) =
        test_state_mock(Arc::new(Phase2cShotEngine(dst)), sink, Arc::new(Vec::new));
    ui.show().unwrap();
    flush_ui();

    state.initialize(Some(prefs_path));
    drain_all(&mut state, &mut disc_rx).await;

    // Surface a friendly error banner alongside the Home startup notice.
    let home_err = directories::BaseDirs::new()
        .map(|d| d.home_dir().join("Minecraft/saves/World/session.lock"))
        .unwrap_or_else(|| PathBuf::from("/home/user/Minecraft/saves/World/session.lock"));
    state.report_error(EngineError::Failed(format!(
        "session lock unavailable: {}",
        home_err.display()
    )));
    flush_ui();
    capture(&ui, "phase2c-home-startup-notice");

    // Friendly Report failures + expanded redacted technical details + Save details button.
    state.handle_command(ControllerCommand::DismissError);
    let mut run = Run::restore("snap-20261213-unclean");
    run.outcome_details = Some(crate::errors::redact_home(&format!(
        "operation failed: session lock unavailable: {}",
        home_err.display()
    )));
    let report = Report {
        completed: vec!["options.txt".into()],
        failed: vec![
            FailedAction {
                kind: FailureKind::UndoConflict,
                action_id: "servers.dat".into(),
                reason: "conflict: file changed since execution".into(),
            },
            FailedAction {
                kind: FailureKind::Failed,
                action_id: "saves/Survival".into(),
                reason: format!("permission denied at {}", home_err.display()),
            },
        ],
        snapshot_id: Some("snap-20261213-unclean".into()),
        resolved_destinations: Default::default(),
    };
    let view = result::build(
        &run,
        Some(&report),
        "Finished with issues. Review the details below.",
    );
    ui.set_current_screen(Screen::Progress);
    ui.set_executing(false);
    ui.set_result(view);
    ui.set_report_show_details(true);
    flush_ui();
    capture(&ui, "phase2c-report-friendly-errors");
    ui.set_report_show_details(false);

    // Undo destructive dialog (default Cancel focus + exact path + Minecraft closed checkbox).
    state.handle_command(ControllerCommand::Navigate(Screen::Backups));
    drain_all(&mut state, &mut disc_rx).await;
    flush_ui();
    let registered_path = crate::backups::snapshot_path(&state.snapshots[0], &state.instances)
        .map(review::path)
        .unwrap();
    assert_eq!(registered_path, review::path(&dst_dir));
    ui.set_undo_path(registered_path.clone().into());
    ui.set_undo_id("snap-20261213-unclean".into());
    flush_ui();
    capture(&ui, "phase2c-undo-dialog");
    ui.set_undo_id("".into());
    ui.set_undo_path("".into());

    // Delete backup destructive dialog (default Cancel focus + exact path + Minecraft closed checkbox).
    ui.set_delete_path(registered_path.into());
    ui.set_delete_id("snap-20261213-unclean".into());
    flush_ui();
    capture(&ui, "phase2c-delete-dialog");
    ui.set_delete_id("".into());
    ui.set_delete_path("".into());

    state.instances.clear();
    state.handle_command(ControllerCommand::RefreshSnapshots);
    drain_all(&mut state, &mut disc_rx).await;
    flush_ui();
    assert!(ui.get_snapshots().row_data(0).unwrap().path.is_empty());
    capture(&ui, "phase2c-backup-destination-unavailable");

    ui.hide().unwrap();
}

#[tokio::test]
#[ignore = "Requires a Wayland session and Spectacle"]
async fn capture_phase4() {
    use carryover_types::{Action, ConflictPolicy, Destination, PlanRequest};
    use slint::Model;

    let ui = MainWindow::new().unwrap();
    ui.window()
        .set_size(slint::LogicalSize::new(1160.0, 1050.0));
    ui.show().unwrap();
    let sink = Arc::new(SlintUiSink {
        window: ui.as_weak(),
    });
    let (mut state, mut rx) =
        test_state_mock(Arc::new(MockEngine::default()), sink, Arc::new(Vec::new));
    state.handle_command(ControllerCommand::LoadInstances);
    drain_all(&mut state, &mut rx).await;

    let categories = [Category::Xaero, Category::Litematica, Category::Schematics];
    let old_key = "Multiplayer_old.example";
    let new_key = "Multiplayer_new.example";
    let valid_row = crate::RemapRow {
        old_key: old_key.into(),
        new_key: new_key.into(),
        ..Default::default()
    };
    slint::Timer::single_shot(Duration::from_millis(350), || {
        slint::quit_event_loop().unwrap()
    });
    slint::run_event_loop_until_quit().unwrap();
    ui.set_current_screen(Screen::Migrate);
    ui.set_migrate_dest_index(1);
    migration::apply_detect(
        &ui,
        MigrateDetectView {
            source_index: Some(0),
            loading: false,
            error: None,
            error_details: None,
            categories: categories
                .iter()
                .enumerate()
                .map(|(i, category)| DetectedCategory {
                    category: *category,
                    entries: 2 + i as u64,
                    files: 12 + i as u64,
                    bytes: 3_100_000 + i as u64 * 800_000,
                })
                .collect(),
            mods_only_default: false,
        },
    );
    migration::set_remap_rows(&ui, vec![valid_row.clone()]);
    assert!(!ui.get_remap_invalid());
    capture(&ui, "task4-xaero-remap");
    ui.set_migrate_scroll_y(-400.0);
    capture(&ui, "task4b-xaero-ticked-checklist");
    let model = ui.get_categories();
    let index = migration::VISIBLE_CATEGORIES
        .iter()
        .position(|c| *c == Category::Xaero)
        .unwrap();
    let mut item = model.row_data(index).unwrap();
    item.checked = false;
    model.set_row_data(index, item);
    ui.set_migrate_includes_xaero(false);
    ui.set_migrate_scroll_y(-400.0);
    capture(&ui, "task4b-xaero-unticked-checklist");
    ui.set_migrate_includes_xaero(true);
    ui.set_migrate_scroll_y(0.0);
    migration::set_remap_rows(
        &ui,
        vec![crate::RemapRow {
            new_key: "Multiplayer_new/extra".into(),
            ..valid_row
        }],
    );
    assert!(ui.get_remap_invalid());
    assert!(!ui.get_remap_rows().row_data(0).unwrap().error.is_empty());
    capture(&ui, "task4-xaero-invalid-remap");

    let action_paths = [
        (
            Category::Xaero,
            "XaeroWorldMap/Multiplayer_old.example",
            "XaeroWorldMap/Multiplayer_new.example",
        ),
        (
            Category::Litematica,
            "config/litematica.json",
            "config/litematica.json",
        ),
        (
            Category::Schematics,
            "schematics/Observatory.litematic",
            "schematics/Observatory.litematic",
        ),
    ];
    let plan = Plan {
        fingerprint: "fixture".into(),
        request: PlanRequest {
            release_channel: Default::default(),
            from: state.instances[0].id.clone(),
            to: Destination::Existing(state.instances[1].id.clone()),
            include: categories.to_vec(),
            conflict_policy: ConflictPolicy::Overwrite,
            target_version: None,
            mod_selection: None,
            server_remap: [(old_key.into(), new_key.into())].into(),
        },
        actions: action_paths
            .into_iter()
            .enumerate()
            .map(|(i, (category, source, destination))| Action {
                id: format!("fixture-{i}"),
                kind: ActionKind::Copy,
                category,
                source: source.into(),
                destination: destination.into(),
                size_bytes: 230_000,
                selected: true,
            })
            .collect(),
        warnings: vec![
            Warning::ReviewCompatibility {
                category: Category::Schematics,
                entry: Some("Observatory.litematic".into()),
            },
            Warning::ReviewCompatibility {
                category: Category::Schematics,
                entry: Some("Station.schem".into()),
            },
        ],
    };
    let mut view = review::build(&plan, &[], &state.instances, &[]);
    let temporary = tempfile::tempdir().unwrap();
    view.root = review::path(temporary.path());
    review::apply(&ui, Some(Box::new(view)));
    capture(&ui, "task4-review");
    ui.hide().unwrap();
}
