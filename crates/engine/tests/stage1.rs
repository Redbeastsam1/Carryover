//! Every writable path, including the snapshot store, is inside a fresh TempDir.
use carryover_types::*;
use engine::{Engine, RealEngine};
use std::{
    fs,
    path::{Path, PathBuf},
    time::Duration,
};
use tempfile::TempDir;

struct Fixture {
    _temp: TempDir,
    src: PathBuf,
    dst: PathBuf,
    store: PathBuf,
    engine: RealEngine,
}

fn game(id: &str, root: &Path) -> Instance {
    Instance {
        id: id.into(),
        name: id.into(),
        root: root.into(),
        launcher: Launcher::Folder,
        loader: Loader::Unknown,
        version: McVersion {
            release: "unknown".into(),
            data_version: None,
        },
    }
}

impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let src = temp.path().join("src");
        let dst = temp.path().join("dst");
        let store = temp.path().join("app/snapshots");
        fs::create_dir(&src).unwrap();
        fs::create_dir(&dst).unwrap();
        let engine = RealEngine::new(vec![game("src", &src), game("dst", &dst)])
            .unwrap()
            .with_snapshot_store(backup::Store::at(store.clone()));
        Self {
            _temp: temp,
            src,
            dst,
            store,
            engine,
        }
    }
    fn plan(&self, paths: &[&str]) -> Plan {
        let mut plan = Plan {
            request: PlanRequest {
                release_channel: Default::default(),
                from: "src".into(),
                to: Destination::Existing("dst".into()),
                include: vec![Category::Worlds],
                conflict_policy: ConflictPolicy::Overwrite,
                target_version: None,
                mod_selection: None,
                server_remap: Default::default(),
            },
            actions: paths
                .iter()
                .map(|name| Action {
                    id: name.to_string(),
                    kind: ActionKind::Copy,
                    source: name.into(),
                    destination: name.into(),
                    category: Category::Worlds,
                    size_bytes: 0,
                    selected: true,
                })
                .collect(),
            warnings: vec![],
            fingerprint: String::new(),
        };
        plan.fingerprint = self.engine.fingerprint(&plan).unwrap();
        plan
    }
    async fn events(&self, cmd: EngineCommand) -> Vec<Event> {
        let stream_op = matches!(
            cmd,
            EngineCommand::Execute { .. } | EngineCommand::Undo { .. }
        );
        let mut stream = self.engine.submit(cmd);
        if stream_op {
            assert!(matches!(stream.recv().await, Some(Event::Started { .. })));
        }
        let mut result = vec![];
        while let Some(event) = stream.recv().await {
            result.push(event)
        }
        result
    }
}

fn execute(plan: Plan) -> EngineCommand {
    EngineCommand::Execute {
        plan,
        continue_on_error: false,
    }
}

#[tokio::test]
async fn stages_results_and_conflicted_undo() {
    let f = Fixture::new();
    fs::write(f.src.join("a"), b"123").unwrap();
    let p = f.plan(&["a"]);
    let xaero = PathBuf::from("XaeroWaypoints/Multiplayer_example");
    fs::create_dir_all(f.src.join(&xaero)).unwrap();
    fs::write(f.src.join(&xaero).join("waypoints.txt"), b"point").unwrap();
    let mut request = p.request.clone();
    request.include = vec![Category::Xaero];
    let result = f.events(EngineCommand::Plan(request)).await;
    let [Event::PlanReady(plan), Event::Completed] = result.as_slice() else {
        panic!("{result:?}");
    };
    assert_eq!(plan.actions.len(), 1);
    let action = &plan.actions[0];
    assert_eq!(action.category, Category::Xaero);
    assert_eq!(action.kind, ActionKind::Copy);
    assert_eq!(action.source, xaero);
    assert_eq!(action.destination, xaero);
    assert_eq!(action.size_bytes, 5);
    assert!(action.selected);
    assert!(!plan.fingerprint.is_empty());
    assert!(!f.store.exists());
    let mut empty = p.request.clone();
    empty.include.clear();
    assert!(
        matches!(f.events(EngineCommand::Plan(empty)).await.as_slice(),
            [Event::Error(EngineError::Failed(reason))] if reason.contains("select at least one migration category"))
    );
    assert!(!f.store.exists());
    let mut tampered = p.clone();
    tampered.actions[0].destination = "../escaped".into();
    assert_eq!(
        f.events(execute(tampered)).await,
        [Event::Error(EngineError::InvalidPlan)]
    );
    assert!(!f.store.exists());
    let events = f.events(execute(p)).await;
    let [Event::Stage(Stage::Backup), Event::Stage(Stage::Execute), progress @ .., Event::Stage(Stage::Verify), Event::Report(report), Event::Completed] =
        events.as_slice()
    else {
        panic!("{events:?}")
    };
    assert_eq!(report.completed, ["a"]);
    assert!(progress.iter().all(|e| matches!(e, Event::Progress { .. })));
    for unit in [ProgressUnit::Bytes, ProgressUnit::Items] {
        assert!(progress.iter().any(|e|matches!(e,Event::Progress{action_id,unit:u,done,total,..} if action_id=="a" && *u==unit && done==total && *done>0)));
    }
    let id = report.snapshot_id.clone().unwrap();
    let list = f.events(EngineCommand::ListSnapshots).await;
    assert!(
        matches!(list.as_slice(),[Event::Snapshots(rows),Event::Completed] if rows[0].id==id && rows[0].can_undo)
    );
    fs::write(f.dst.join("a"), b"user edit").unwrap();
    let undo = f.events(EngineCommand::Undo { snapshot_id: id }).await;
    assert!(
        matches!(undo.as_slice(),[Event::Stage(Stage::Undo),Event::Stage(Stage::Verify),Event::Report(r),Event::Error(_)] if r.failed[0].kind==FailureKind::UndoConflict && r.failed[0].action_id=="a" && r.completed.is_empty())
    );
    assert_eq!(fs::read(f.dst.join("a")).unwrap(), b"user edit");
}

#[tokio::test]
async fn drop_during_directory_copy_preserves_finished_action() {
    let f = Fixture::new();
    fs::write(f.src.join("first"), b"done").unwrap();
    fs::create_dir(f.src.join("group")).unwrap();
    fs::write(f.src.join("group/a"), b"overwrite").unwrap();
    fs::create_dir(f.dst.join("group")).unwrap();
    fs::write(f.dst.join("group/a"), b"original").unwrap();
    fs::write(f.src.join("group/b"), vec![42; 1024 * 1024]).unwrap();
    fs::write(f.src.join("last"), b"never").unwrap();
    let plan = f.plan(&["first", "group", "last"]);
    let mut stream = f.engine.submit(execute(plan));
    assert!(matches!(stream.recv().await, Some(Event::Started { .. })));
    assert_eq!(stream.recv().await, Some(Event::Stage(Stage::Backup)));
    assert_eq!(stream.recv().await, Some(Event::Stage(Stage::Execute)));
    loop {
        match stream.recv().await.expect("early channel close") {
            Event::Progress {
                action_id,
                done,
                unit: ProgressUnit::Bytes,
                ..
            } if action_id == "group" && done > 65536 => break,
            Event::Progress { .. } => {}
            e => panic!("{e:?}"),
        }
    }
    drop(stream);
    // Wait for rollback to close the store lock. Do not race TempDir cleanup.
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let lock = fs::OpenOptions::new()
                .write(true)
                .open(f.store.join("store.lock"))
                .unwrap();
            if lock.try_lock().is_ok() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(fs::read(f.dst.join("first")).unwrap(), b"done");
    assert_eq!(fs::read(f.dst.join("group/a")).unwrap(), b"original");
    assert_eq!(fs::read_dir(f.dst.join("group")).unwrap().count(), 1);
    assert!(!f.dst.join("last").exists());
    let events = f.events(EngineCommand::ListSnapshots).await;
    let [Event::Snapshots(rows), Event::Completed] = events.as_slice() else {
        panic!("{events:?}")
    };
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].completed_count, 1);
    let id = rows[0].id.clone();
    let manifest: serde_json::Value =
        serde_json::from_slice(&fs::read(f.store.join(&id).join("manifest.json")).unwrap())
            .unwrap();
    assert_eq!(manifest["completed"], serde_json::json!(["first"]));
    let undo = EngineCommand::Undo { snapshot_id: id };
    let events = f.events(undo.clone()).await;
    assert!(
        matches!(events.as_slice(),[Event::Stage(Stage::Undo),..,Event::Stage(Stage::Verify),Event::Report(r),Event::Completed] if r.completed==["first"])
    );
    assert!(!f.dst.join("first").exists());
    assert!(
        matches!(f.events(undo).await.as_slice(),[Event::Stage(Stage::Undo),Event::Stage(Stage::Verify),Event::Report(r),Event::Completed] if r.completed.is_empty() && r.failed.is_empty())
    );
}

#[tokio::test]
async fn refusal_busy_game_and_unallocated_backup_failure() {
    let f = Fixture::new();
    fs::write(f.src.join("a"), b"a").unwrap();
    let p = f.plan(&["a"]);
    fs::write(f.src.join("a"), b"stale").unwrap();
    assert_eq!(
        f.events(execute(p)).await,
        [Event::Error(EngineError::InvalidPlan)]
    );
    let p = f.plan(&["a"]);
    let lock = fs::File::create(f.dst.join("session.lock")).unwrap();
    lock.try_lock().unwrap();
    assert!(matches!(
        f.events(execute(p.clone())).await.as_slice(),
        [Event::Warning(Warning::GameRunning), Event::Error(_)]
    ));
    drop(lock);
    fs::create_dir_all(&f.store).unwrap();
    let lock = fs::File::create(f.store.join("store.lock")).unwrap();
    lock.try_lock().unwrap();
    assert!(matches!(
        f.events(execute(p)).await.as_slice(),
        [Event::Stage(Stage::Backup), Event::Error(_)]
    ));
    assert!(!f.dst.join("a").exists());
}

#[tokio::test]
async fn action_failure_reports_before_error_in_both_modes() {
    for keep in [false, true] {
        let f = Fixture::new();
        fs::write(f.src.join("first"), vec![1; 512 * 1024]).unwrap();
        for name in ["bad", "last"] {
            fs::write(f.src.join(name), b"x").unwrap();
        }
        let plan = f.plan(&["first", "bad", "last"]);
        let mut stream = f.engine.submit(EngineCommand::Execute {
            plan,
            continue_on_error: keep,
        });
        assert!(matches!(stream.recv().await, Some(Event::Started { .. })));
        assert_eq!(stream.recv().await, Some(Event::Stage(Stage::Backup)));
        assert_eq!(stream.recv().await, Some(Event::Stage(Stage::Execute)));
        // The two-slot channel will block during the first large file.
        fs::write(f.dst.join("bad"), b"external").unwrap();
        let mut rest = vec![];
        while let Some(e) = stream.recv().await {
            rest.push(e);
        }
        let [progress @ .., Event::Stage(Stage::Verify), Event::Report(r), Event::Error(_)] =
            rest.as_slice()
        else {
            panic!("{rest:?}")
        };
        assert!(progress.iter().all(|e| matches!(e, Event::Progress { .. })));
        assert!(f
            .store
            .join(r.snapshot_id.as_ref().unwrap())
            .join("manifest.json")
            .is_file());
        assert_eq!(r.failed.len(), 1);
        assert_eq!(r.failed[0].action_id, "bad");
        assert_eq!(
            r.completed,
            if keep {
                vec!["first", "last"]
            } else {
                vec!["first"]
            }
        );
        assert_eq!(f.dst.join("last").exists(), keep);
    }
}

#[cfg(unix)]
#[tokio::test]
async fn backup_failure_after_allocation_reports_snapshot() {
    let f = Fixture::new();
    fs::write(f.src.join("a"), b"replacement").unwrap();
    fs::write(f.dst.join("a"), b"original").unwrap();
    fs::create_dir(f.src.join("dir")).unwrap();
    // Backpressure from three warnings holds the worker before Backup.
    for i in 0..4 {
        std::os::unix::fs::symlink("../a", f.src.join(format!("dir/{i}"))).unwrap();
    }
    let mut rx = f.engine.submit(execute(f.plan(&["dir", "a"])));
    assert!(matches!(rx.recv().await, Some(Event::Started { .. })));
    assert!(matches!(
        rx.recv().await,
        Some(Event::Warning(Warning::SymlinkSkipped { .. }))
    ));
    fs::write(f.dst.join("a"), b"changed").unwrap();
    for _ in 0..3 {
        assert!(matches!(
            rx.recv().await,
            Some(Event::Warning(Warning::SymlinkSkipped { .. }))
        ));
    }
    assert_eq!(rx.recv().await, Some(Event::Stage(Stage::Backup)));
    let Some(Event::Report(report)) = rx.recv().await else {
        panic!("missing snapshot report")
    };
    assert!(f.store.join(report.snapshot_id.unwrap()).is_dir());
    assert_eq!(report.failed[0].action_id, "a");
    assert!(matches!(rx.recv().await, Some(Event::Error(_))));
    assert_eq!(rx.recv().await, None);
    assert_eq!(fs::read(f.dst.join("a")).unwrap(), b"changed");
}

#[tokio::test]
async fn cancel_keeps_report_and_deletion_requires_confirmation() {
    let f = Fixture::new();
    fs::write(f.src.join("one"), vec![3; 524288]).unwrap();
    fs::write(f.src.join("two"), b"later").unwrap();
    let mut stream = f.engine.submit(execute(f.plan(&["one", "two"])));
    let Some(Event::Started {
        operation_id,
        total_actions: 2,
        total_bytes: 524293,
    }) = stream.recv().await
    else {
        panic!("missing totals")
    };
    while !matches!(stream.recv().await.unwrap(), Event::Progress { .. }) {}
    assert_eq!(
        f.events(EngineCommand::Cancel { operation_id }).await,
        [Event::Completed]
    );
    let mut last = 0;
    let id = loop {
        match stream.recv().await.unwrap() {
            Event::Progress { bytes_done, .. } => {
                assert!(last <= bytes_done);
                last = bytes_done;
            }
            Event::Stage(Stage::Verify) => {}
            Event::Report(r) => {
                assert_eq!(r.completed, ["one"]);
                break r.snapshot_id.unwrap();
            }
            e => panic!("{e:?}"),
        }
    };
    assert_eq!(last, 524288);
    assert!(matches!(stream.recv().await, Some(Event::Error(_))));
    assert_eq!(stream.recv().await, None);
    let delete = |force| EngineCommand::DeleteSnapshot {
        snapshot_id: id.clone(),
        force,
    };
    assert!(matches!(
        f.events(delete(false)).await.as_slice(),
        [Event::Error(_)]
    ));
    assert!(matches!(
        f.events(EngineCommand::DeleteSnapshot {
            snapshot_id: "../dst".into(),
            force: true
        })
        .await
        .as_slice(),
        [Event::Error(_)]
    ));
    assert!(f.dst.join("one").is_file());
    assert!(!f.dst.join("two").exists());
    f.events(EngineCommand::Undo {
        snapshot_id: id.clone(),
    })
    .await;
    assert_eq!(f.events(delete(false)).await, [Event::Completed]);
    assert!(!f.store.join(id).exists());
    let result = f.events(execute(f.plan(&["two"]))).await;
    let [.., Event::Report(report), Event::Completed] = result.as_slice() else {
        panic!()
    };
    assert_eq!(
        f.events(EngineCommand::DeleteSnapshot {
            snapshot_id: report.snapshot_id.clone().unwrap(),
            force: true
        })
        .await,
        [Event::Completed]
    );
    assert!(f.dst.join("two").exists());
}
