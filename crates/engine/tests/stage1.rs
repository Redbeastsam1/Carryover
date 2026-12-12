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
                from: "src".into(),
                to: Destination::Existing("dst".into()),
                include: vec![Category::Worlds],
                conflict_policy: ConflictPolicy::Overwrite,
                target_version: None,
                mod_selection: None,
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
        let mut stream = self.engine.submit(cmd);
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
    assert!(
        matches!(f.events(EngineCommand::Plan(p.request.clone())).await.as_slice(),[Event::Error(EngineError::Failed(s))] if s.contains("not implemented"))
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
    for unit in [ProgressUnit::Bytes, ProgressUnit::Items] {
        assert!(progress.iter().any(|e|matches!(e,Event::Progress{action_id,unit:u,done,total} if action_id=="a" && *u==unit && done==total && *done>0)));
    }
    let id = report.snapshot_id.clone().unwrap();
    let list = f.events(EngineCommand::ListSnapshots).await;
    assert!(
        matches!(list.as_slice(),[Event::Snapshots(rows),Event::Completed] if rows[0].id==id && rows[0].can_undo)
    );
    fs::write(f.dst.join("a"), b"user edit").unwrap();
    let undo = f.events(EngineCommand::Undo { snapshot_id: id }).await;
    assert!(
        matches!(undo.as_slice(),[Event::Stage(Stage::Undo),Event::Stage(Stage::Verify),Event::Report(r),Event::Error(_)] if r.failed[0].action_id=="a" && r.completed.is_empty())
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
    loop {
        match stream.recv().await.expect("early channel close") {
            Event::Progress {
                action_id,
                done,
                unit: ProgressUnit::Bytes,
                ..
            } if action_id == "group" && done > 65536 => break,
            Event::Error(e) => panic!("{e}"),
            _ => {}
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
        matches!(f.events(undo).await.as_slice(),[..,Event::Report(r),Event::Completed] if r.completed.is_empty() && r.failed.is_empty())
    );
}
