use carryover_types::*;
use engine::{Engine, MockEngine};

async fn events(cmd: EngineCommand) -> Vec<Event> {
    collect(&MockEngine::default(), cmd).await
}

async fn collect(engine: &MockEngine, cmd: EngineCommand) -> Vec<Event> {
    let mut rx = engine.submit(cmd.clone());
    let mut result = vec![];
    if matches!(
        cmd,
        EngineCommand::Execute { .. } | EngineCommand::Undo { .. }
    ) {
        assert!(matches!(rx.recv().await, Some(Event::Started { .. })));
    }
    while let Some(e) = rx.recv().await {
        result.push(e)
    }
    result
}

async fn preview() -> Plan {
    let result = events(EngineCommand::Plan(PlanRequest {
        release_channel: Default::default(),
        mod_selection: None,
        server_remap: Default::default(),
        from: "vanilla".into(),
        to: Destination::Existing("prism".into()),
        target_version: None,
        conflict_policy: ConflictPolicy::Overwrite,
        include: vec![Category::Options, Category::Worlds],
    }))
    .await;
    assert!(matches!(
        result.as_slice(),
        [
            Event::Warning(Warning::Downgrade { .. }),
            Event::Warning(Warning::DestinationExists { .. }),
            Event::PlanReady(_),
            Event::Completed
        ]
    ));
    match &result[2] {
        Event::PlanReady(plan) => plan.clone(),
        _ => unreachable!(),
    }
}

#[tokio::test]
async fn review_and_execute() {
    let mut p = preview().await;
    assert_eq!(p, preview().await);
    p.actions[1].selected = false;
    let expected = p.actions[0].clone();
    let result = events(EngineCommand::Execute {
        plan: p,
        continue_on_error: false,
    })
    .await;
    let [Event::Stage(Stage::Backup), Event::Stage(Stage::Execute), progress @ .., Event::Stage(Stage::Verify), Event::Report(report), Event::Completed] =
        result.as_slice()
    else {
        panic!("unexpected execution stream: {result:?}")
    };
    assert_eq!(progress.len(), 3);
    for (event, bytes) in progress
        .iter()
        .zip([0, expected.size_bytes / 2, expected.size_bytes])
    {
        assert_eq!(
            event,
            &Event::Progress {
                bytes_done: bytes,
                action_id: expected.id.clone(),
                done: bytes,
                total: expected.size_bytes,
                unit: ProgressUnit::Bytes
            }
        );
    }
    assert_eq!(report.completed, [expected.id]);
    let snapshot_id = report.snapshot_id.clone().unwrap();
    assert!(matches!(
        events(EngineCommand::Undo { snapshot_id }).await.as_slice(),
        [
            Event::Stage(Stage::Undo),
            Event::Report(_),
            Event::Completed
        ]
    ));
}

#[tokio::test]
async fn reject_modified_destination() {
    let mut p = preview().await;
    p.actions[0].destination = "elsewhere".into();
    assert_eq!(
        events(EngineCommand::Execute {
            plan: p,
            continue_on_error: false
        })
        .await,
        [Event::Error(EngineError::InvalidPlan)]
    );
}

#[tokio::test]
async fn discovery_and_errors() {
    assert!(
        matches!(events(EngineCommand::Instances).await.as_slice(),[Event::Instances(rows),Event::Completed] if rows.len()==3)
    );
    assert!(
        matches!(events(EngineCommand::Mods{instance:"prism".into()}).await.as_slice(),[Event::Mods(rows),Event::Completed] if rows.iter().any(|m|matches!(m.status,UpdateStatus::Available{..})))
    );
    assert_eq!(
        events(EngineCommand::Mods {
            instance: "missing".into()
        })
        .await,
        [Event::Error(EngineError::UnknownInstance("missing".into()))]
    );
}

#[tokio::test]
async fn stale_preview_rejected_before_backup() {
    let mut plan = preview().await;
    assert!(!plan.fingerprint.is_empty());
    plan.fingerprint.push('!');
    assert_eq!(
        events(EngineCommand::Execute {
            plan,
            continue_on_error: true
        })
        .await,
        [Event::Error(EngineError::InvalidPlan)]
    );
    let mut plan = preview().await;
    plan.request.include.reverse();
    assert_eq!(
        events(EngineCommand::Execute {
            plan,
            continue_on_error: false
        })
        .await,
        [Event::Error(EngineError::InvalidPlan)]
    );
}

#[tokio::test]
async fn failure_policy() {
    let plan = preview().await;
    let first = &plan.actions[0].id;
    let engine = MockEngine::failing_action(first);
    for continue_on_error in [false, true] {
        let stream = collect(
            &engine,
            EngineCommand::Execute {
                plan: plan.clone(),
                continue_on_error,
            },
        )
        .await;
        let [.., Event::Stage(Stage::Verify), Event::Report(report), Event::Completed] =
            stream.as_slice()
        else {
            panic!("{stream:?}")
        };
        assert_eq!(report.failed.len(), 1);
        assert_eq!(&report.failed[0].action_id, first);
        assert!(!report.failed[0].reason.is_empty());
        if continue_on_error {
            assert_eq!(report.completed, [plan.actions[1].id.as_str()])
        } else {
            assert!(report.completed.is_empty())
        }
    }
}

#[tokio::test]
async fn settings_and_snapshots() {
    let engine = MockEngine::default();
    let settings = Settings {
        backup_dir: Some("存档".into()),
        ..Settings::default()
    };
    for cmd in [
        EngineCommand::SetSettings(settings.clone()),
        EngineCommand::GetSettings,
    ] {
        assert_eq!(
            collect(&engine.clone(), cmd).await,
            [Event::Settings(settings.clone()), Event::Completed]
        );
    }
    assert_eq!(
        events(EngineCommand::GetSettings).await,
        [Event::Settings(Settings::default()), Event::Completed]
    );
    assert!(
        matches!(events(EngineCommand::ListSnapshots).await.as_slice(),[Event::Snapshots(rows),Event::Completed] if rows[0].id=="mock-backup")
    );
}

async fn planned(request: PlanRequest) -> Plan {
    let stream = events(EngineCommand::Plan(request)).await;
    let [.., Event::PlanReady(plan), Event::Completed] = stream.as_slice() else {
        panic!("{stream:?}")
    };
    plan.clone()
}

#[tokio::test]
async fn conflicts() {
    let mut request = preview().await.request;
    request.conflict_policy = ConflictPolicy::Skip;
    let skipped = planned(request.clone()).await;
    assert_eq!(skipped.actions[1].kind, ActionKind::Skip);
    assert!(!skipped.actions[1].selected);
    request.conflict_policy = ConflictPolicy::KeepBoth;
    let both = planned(request).await;
    assert_eq!(both.actions[1].kind, ActionKind::CopyAs);
    assert_ne!(both.actions[1].destination, skipped.actions[1].destination);
}

#[tokio::test]
async fn updates_require_review() {
    let version = McVersion {
        release: "1.21".into(),
        data_version: Some(3953),
    };
    let check = events(EngineCommand::CheckModUpdates {
        release_channel: Default::default(),
        kind: Default::default(),
        instance: "prism".into(),
        target_version: version.clone(),
    })
    .await;
    let [Event::Mods(rows), Event::Completed] = check.as_slice() else {
        panic!("{check:?}")
    };
    assert!(rows.iter().any(|m|matches!(&m.status,UpdateStatus::NoBuildForTarget{alternatives} if !alternatives.is_empty())));
    let mut request = PlanRequest {
        release_channel: Default::default(),
        mod_selection: None,
        server_remap: Default::default(),
        from: "prism".into(),
        to: Destination::NewInstance {
            name: "新".into(),
            version,
            loader: Loader::Fabric,
            launcher: Launcher::Prism,
        },
        target_version: None,
        include: vec![Category::Mods],
        conflict_policy: ConflictPolicy::Skip,
    };
    let p = planned(request.clone()).await;
    assert!(
        matches!(&p.actions[0].kind,ActionKind::Download{project_id,..} if project_id=="sodium")
    );
    let stream = events(EngineCommand::Execute {
        plan: p,
        continue_on_error: false,
    })
    .await;
    assert!(
        matches!(stream.as_slice(),[..,Event::Report(r),Event::Completed] if r.completed.len()==1)
    );
    request.target_version = Some(McVersion {
        release: "unknown".into(),
        data_version: None,
    });
    assert_eq!(planned(request).await.actions[0].kind, ActionKind::Skip);
}

#[tokio::test]
async fn select_mod_by_both_installed_name_and_project() {
    let stream = events(EngineCommand::CheckModUpdates {
        release_channel: Default::default(),
        kind: Default::default(),
        instance: "prism".into(),
        target_version: McVersion {
            release: "1.21".into(),
            data_version: None,
        },
    })
    .await;
    let [Event::Mods(rows), Event::Completed] = stream.as_slice() else {
        panic!("expected mod results")
    };
    let row = rows.iter().find(|row| row.id == "sodium").unwrap();
    assert!(rows
        .iter()
        .any(|m| matches!(&m.status, UpdateStatus::Unreadable { .. }) && m.project_id.is_none()));
    let selection = ModSelection {
        file_name: row.file_name.clone(),
        project_id: row.project_id.clone().unwrap(),
    };
    let mut request = PlanRequest {
        release_channel: Default::default(),
        from: "prism".into(),
        to: Destination::Existing("folder".into()),
        target_version: None,
        conflict_policy: ConflictPolicy::Skip,
        include: vec![Category::Worlds, Category::Mods],
        mod_selection: None,
        server_remap: Default::default(),
    };
    let all = planned(request.clone()).await;
    assert_eq!(all.actions.len(), 2);
    for subset in [
        vec![],
        vec![ModSelection {
            file_name: "other.jar".into(),
            ..selection.clone()
        }],
        vec![ModSelection {
            project_id: "other".into(),
            ..selection.clone()
        }],
    ] {
        request.mod_selection = Some(subset);
        let preview = planned(request.clone()).await;
        assert_eq!(preview.actions.len(), 1);
        assert_eq!(preview.actions[0].category, Category::Worlds);
    }
    request.mod_selection = Some(vec![selection]);
    let selected = planned(request).await;
    assert_eq!(all.actions, selected.actions);
    assert_ne!(all.fingerprint, selected.fingerprint);
    let download = &selected.actions[1];
    let UpdateStatus::Available {
        version_id,
        url,
        sha512,
        file_name,
        ..
    } = &row.status
    else {
        panic!("expected available build")
    };
    assert!(download.destination.ends_with(file_name));
    assert_eq!(
        download.kind,
        ActionKind::Download {
            project_id: "sodium".into(),
            version_id: version_id.clone(),
            sha: sha512.clone(),
            url: url.clone()
        }
    );
}
