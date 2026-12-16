//! Synthetic jars, temporary roots, in-memory transport. No live requests.
use carryover_types::*;
use engine::{Engine, RealEngine};
use providers::{DownloadBody, DownloadResponse, Http, Response};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
};
use zip::{write::SimpleFileOptions, ZipWriter};

const DATA: &[u8] = b"verified update bytes";
const SHA:&str="7084acd4fb13927fa64d2e38f62af25ab2f946a0ba3c9c56fe81e9733b2c9f8520311f075d50296c721b6b233d54638523da7f9003da50241289207caad7cc86";
struct Fake {
    projects: BTreeMap<String, String>,
    mode: &'static str,
    posts: Arc<AtomicUsize>,
}
impl Http for Fake {
    async fn post(&self, url: &str, _: &str, body: &Value) -> Result<Response, EngineError> {
        self.posts.fetch_add(1, Ordering::SeqCst);
        let latest = url.ends_with("/update");
        let mut data = json!({});
        for key in body["hashes"].as_array().unwrap() {
            let hash = key.as_str().unwrap();
            let id = &self.projects[hash];
            if id == "unknown" || (latest && id == "missing") {
                continue;
            }
            let ver = if latest && id != "current" { "2" } else { "1" };
            let filename = match self.mode {
                "malicious" => "../x.jar".into(),
                "mixed" if id == "b" => format!("{id}.jar"),
                "same" => format!("{id}.jar"),
                _ => format!("{id}-next.jar"),
            };
            data[hash] = json!({"id":ver,"project_id":id,"version_number":ver,"dependencies":[
                {"dependency_type":"required","project_id":"api"},
                {"dependency_type":"required","project_id":id},
                {"dependency_type":"optional","project_id":"ignore"}],
                "files":[{"primary":true,"filename":filename,"size":DATA.len(),"hashes":{"sha512":SHA},"url":format!("https://cdn.modrinth.com/data/{id}")}]});
        }
        Ok(Response {
            status: 200,
            remaining: None,
            reset_seconds: None,
            retry_after: None,
            body: data,
        })
    }
    async fn get(&self, url: &str, _: &str) -> Result<DownloadResponse, EngineError> {
        let mut chunks: Vec<_> = DATA.chunks(2).map(|b| Ok(b.to_vec())).collect();
        let mut length = DATA.len() as u64;
        let mut status = 200;
        match self.mode {
            "bad hash" => chunks[0] = Ok(vec![0, 1]),
            "truncated" => {
                chunks.pop();
            }
            "oversized" => length = providers::MAX_JAR_BYTES + 1,
            "redirect" => status = 302,
            "disconnect" if url.ends_with("/b") => {
                chunks[1] = Err(EngineError::Failed("disconnect".into()))
            }
            _ => {}
        }
        Ok(DownloadResponse {
            length: Some(length),
            status,
            remaining: None,
            reset_seconds: None,
            retry_after: None,
            body: DownloadBody::Chunks(chunks),
        })
    }
}

struct Fixture {
    tmp: tempfile::TempDir,
    engine: RealEngine<Fake>,
    posts: Arc<AtomicUsize>,
}
fn version() -> McVersion {
    McVersion {
        release: "1.21".into(),
        data_version: None,
    }
}
fn tree(dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    fs::read_dir(dir)
        .unwrap()
        .map(|entry| {
            let path = entry.unwrap().path();
            (path.clone(), fs::read(path).unwrap())
        })
        .collect()
}
impl Fixture {
    fn new(mode: &'static str, ids: &[&str]) -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        for name in ["source/mods", "target/mods", "new"] {
            fs::create_dir_all(root.join(name)).unwrap();
        }
        let mut projects = BTreeMap::new();
        for id in ids {
            let path = root.join(format!("source/mods/{id}.jar"));
            let mut jar = ZipWriter::new(fs::File::create(&path).unwrap());
            jar.start_file("fabric.mod.json", SimpleFileOptions::default())
                .unwrap();
            jar.write_all(
                json!({"id":id,"name":id,"version":"1"})
                    .to_string()
                    .as_bytes(),
            )
            .unwrap();
            jar.finish().unwrap();
            projects.insert(scanner::read_jar(&path).unwrap().sha512, id.to_string());
        }
        let instances = ["source", "target"].map(|id| Instance {
            id: id.into(),
            name: id.into(),
            root: root.join(id),
            loader: Loader::Fabric,
            launcher: Launcher::Folder,
            version: version(),
        });
        let posts = Arc::default();
        let engine = RealEngine::with_http(
            instances.into(),
            Fake {
                projects,
                mode,
                posts: Arc::clone(&posts),
            },
        )
        .with_new_instance_parent(root.join("new"))
        .with_snapshot_store(backup::Store::at(root.join("store")));
        Self { tmp, engine, posts }
    }
    fn path(&self, p: &str) -> PathBuf {
        self.tmp.path().join(p)
    }
    fn request(&self, to: &str) -> PlanRequest {
        PlanRequest {
            release_channel: Default::default(),
            from: "source".into(),
            to: Destination::Existing(to.into()),
            target_version: Some(version()),
            include: vec![Category::Mods],
            mod_selection: None,
            server_remap: Default::default(),
            conflict_policy: ConflictPolicy::Overwrite,
        }
    }
    async fn events(&self, cmd: EngineCommand) -> Vec<Event> {
        let mut rx = self.engine.submit(cmd);
        let mut events = vec![];
        while let Some(e) = rx.recv().await {
            events.push(e);
        }
        events
    }
    async fn plan(&self, req: PlanRequest) -> Plan {
        let events = self.events(EngineCommand::Plan(req)).await;
        let [warnings @ .., Event::PlanReady(p), Event::Completed] = events.as_slice() else {
            panic!("{events:?}")
        };
        assert_eq!(
            warnings,
            p.warnings
                .iter()
                .cloned()
                .map(Event::Warning)
                .collect::<Vec<_>>()
        );
        p.clone()
    }
    async fn run(&self, plan: Plan, keep: bool) -> Report {
        let count = self.posts.load(Ordering::SeqCst);
        let events = self
            .events(EngineCommand::Execute {
                plan,
                continue_on_error: keep,
            })
            .await;
        assert_eq!(self.posts.load(Ordering::SeqCst), count);
        let [Event::Started { .. }, .., Event::Stage(Stage::Verify), Event::Report(r), end] =
            events.as_slice()
        else {
            panic!("{events:?}")
        };
        assert_eq!(matches!(end, Event::Completed), r.failed.is_empty());
        r.clone()
    }
    async fn undo(&self, r: Report) {
        let events = self
            .events(EngineCommand::Undo {
                snapshot_id: r.snapshot_id.unwrap(),
            })
            .await;
        assert!(
            matches!(events.last(), Some(Event::Completed)),
            "{events:?}"
        );
    }
}

#[tokio::test]
async fn in_place_and_same_name_roundtrip() {
    for mode in ["good", "same"] {
        let f = Fixture::new(mode, &["a", "current"]);
        let mods = f.path("source/mods");
        let before = tree(&mods);
        let p = f.plan(f.request("source")).await;
        assert_eq!(p.actions.len(), if mode == "same" { 1 } else { 2 });
        assert_eq!(
            p.warnings
                .iter()
                .filter(
                    |w| matches!(w,Warning::MissingDependency{dependency,..} if dependency=="api")
                )
                .count(),
            1
        );
        let r = f.run(p, false).await;
        assert!(r.failed.is_empty(), "{r:?}");
        let name = if mode == "same" {
            "a.jar"
        } else {
            "a-next.jar"
        };
        assert_eq!(fs::read(mods.join(name)).unwrap(), DATA);
        assert_eq!(tree(&mods).len(), 2);
        f.undo(r).await;
        assert_eq!(tree(&mods), before);
    }
}

#[tokio::test]
async fn bad_download_preserves_installed_and_existing_target() {
    for mode in ["bad hash", "truncated", "oversized", "redirect"] {
        let f = Fixture::new(mode, &["a"]);
        let mods = f.path("source/mods");
        fs::write(mods.join("a-next.jar"), b"old working file").unwrap();
        let before = tree(&mods);
        let p = f.plan(f.request("source")).await;
        let report = f.run(p, true).await;
        assert!(!report.failed.is_empty());
        if mode == "bad hash" {
            assert_eq!(report.failed[0].kind, FailureKind::VerificationFailed);
        }
        assert_eq!(tree(&mods), before);
    }
}

#[tokio::test]
async fn network_failure_policy() {
    for keep in [true, false] {
        let f = Fixture::new("disconnect", &["a", "b", "c"]);
        let p = f.plan(f.request("target")).await;
        let r = f.run(p, keep).await;
        assert_eq!(r.failed.len(), 1);
        assert_eq!(r.completed.len(), if keep { 2 } else { 1 });
        assert!(!f.path("target/mods/b-next.jar").exists());
        assert_eq!(f.path("target/mods/c-next.jar").exists(), keep);
        f.undo(r).await;
        assert!(tree(&f.path("target/mods")).is_empty());
    }
}

#[tokio::test]
async fn migrate_new_game_root_and_report_skips() {
    let f = Fixture::new("good", &["a", "current", "unknown", "missing"]);
    fs::write(f.path("source/mods/broken.jar"), b"bad").unwrap();
    let mut request = f.request("target");
    request.to = Destination::NewInstance {
        name: "new-game".into(),
        version: version(),
        loader: Loader::Fabric,
        launcher: Launcher::Folder,
    };
    let p = f.plan(request).await;
    assert!(!f.path("new/new-game").exists());
    assert_eq!(
        p.actions
            .iter()
            .filter(|a| a.kind == ActionKind::Skip)
            .count(),
        3
    );
    assert_eq!(
        p.warnings
            .iter()
            .filter(|w| matches!(w, Warning::ReviewCompatibility { .. }))
            .count(),
        3
    );
    let r = f.run(p, false).await;
    assert_eq!(r.completed.len(), 2);
    assert_eq!(
        fs::read(f.path("new/new-game/mods/a-next.jar")).unwrap(),
        DATA
    );
    assert_eq!(
        fs::read(f.path("new/new-game/mods/current.jar")).unwrap(),
        fs::read(f.path("source/mods/current.jar")).unwrap()
    );
    f.undo(r).await;
    assert!(!f.path("new/new-game").exists());
}

#[tokio::test]
async fn selection_is_a_pair_and_delete_cannot_run_alone() {
    let f = Fixture::new("good", &["a", "b"]);
    let mut req = f.request("source");
    req.mod_selection = Some(vec![]);
    assert!(f.plan(req.clone()).await.actions.is_empty());
    for (name, id) in [("a.jar", "b"), ("b.jar", "a"), ("a.jar", "a")] {
        req.mod_selection = Some(vec![ModSelection {
            file_name: name.into(),
            project_id: id.into(),
        }]);
        let mut p = f.plan(req.clone()).await;
        if id != "a" || name != "a.jar" {
            assert!(p.actions.is_empty());
            continue;
        }
        assert_eq!(p.actions.len(), 2);
        p.actions[0].selected = false;
        let orphan = f
            .events(EngineCommand::Execute {
                plan: p.clone(),
                continue_on_error: true,
            })
            .await;
        assert!(matches!(
            orphan.as_slice(),
            [Event::Started { .. }, Event::Error(EngineError::Failed(reason))]
                if reason.contains("orphaned Delete")
        ));
        assert!(!f.path("store").exists());
        assert!(f.path("source/mods/a.jar").exists());
        assert!(!f.path("source/mods/a-next.jar").exists());
        p.actions[1].selected = false;
        assert!(f.run(p, true).await.completed.is_empty());
        assert!(f.path("source/mods/a.jar").exists());
    }
}

#[tokio::test]
async fn reject_unsafe_names_and_urls() {
    let f = Fixture::new("malicious", &["a"]);
    assert!(matches!(
        f.events(EngineCommand::Plan(f.request("target")))
            .await
            .as_slice(),
        [Event::Error(_)]
    ));
    for bad in [
        "../bad.jar",
        r"..\bad.jar",
        "a..b.jar",
        "file.zip",
        "C:foo.jar",
        "NUL.jar",
    ] {
        assert!(backup::jar_path(bad).is_err())
    }
    for bad in [
        "http://cdn.modrinth.com/a",
        "https://evil.com/a",
        "https://cdn.modrinth.com.attacker.invalid/a",
        "https://cdn.modrinth.com@evil.com/a",
    ] {
        assert!(providers::validate_url(bad).is_err())
    }
}

#[tokio::test]
async fn cancel_during_download_keeps_the_old_file_and_reports() {
    let f = Fixture::new("good", &["a"]);
    let before = tree(&f.path("source/mods"));
    let p = f.plan(f.request("source")).await;
    let mut rx = f.engine.submit(EngineCommand::Execute {
        plan: p,
        continue_on_error: false,
    });
    let Some(Event::Started { operation_id, .. }) = rx.recv().await else {
        panic!()
    };
    while !matches!(rx.recv().await.unwrap(), Event::Progress { .. }) {}
    assert_eq!(
        f.events(EngineCommand::Cancel { operation_id }).await,
        [Event::Completed]
    );
    let mut rest = vec![];
    while let Some(e) = rx.recv().await {
        rest.push(e)
    }
    let [.., Event::Report(r), Event::Error(_)] = rest.as_slice() else {
        panic!("{rest:?}")
    };
    assert!(f.path("source/mods/a.jar").exists());
    assert!(r.failed.iter().any(|f| f.reason.contains("a.jar")
        && f.reason.contains("a-next.jar")
        && f.reason.contains("same mod ID")));
    f.undo(r.clone()).await;
    assert_eq!(tree(&f.path("source/mods")), before);
}

#[tokio::test]
async fn existing_target_obeys_policy_and_undo_preserves_external_edits() {
    for policy in [
        ConflictPolicy::Skip,
        ConflictPolicy::Overwrite,
        ConflictPolicy::KeepBoth,
    ] {
        let f = Fixture::new("good", &["a"]);
        let old = f.path("target/mods/a-next.jar");
        fs::write(&old, b"unrelated").unwrap();
        let mut req = f.request("target");
        req.conflict_policy = policy;
        let p = f.plan(req).await;
        assert!(p
            .warnings
            .iter()
            .any(|w| matches!(w, Warning::DestinationExists { .. })));
        let mut r = f.run(p, false).await;
        assert!(r.failed.is_empty());
        if policy == ConflictPolicy::Skip {
            assert!(r.completed.is_empty());
            assert_eq!(fs::read(old).unwrap(), b"unrelated");
            continue;
        }
        let resolved = f
            .path("target")
            .join(&r.resolved_destinations[&r.completed[0]]);
        assert_eq!(fs::read(&resolved).unwrap(), DATA);
        if policy == ConflictPolicy::KeepBoth {
            assert_eq!(resolved, old);
            assert_eq!(tree(&f.path("target/mods")).len(), 1);
            f.undo(r.clone()).await;
            assert_eq!(fs::read(&old).unwrap(), b"unrelated");
            let mut retry = f.request("target");
            retry.conflict_policy = ConflictPolicy::KeepBoth;
            r = f.run(f.plan(retry).await, false).await;
            assert!(r.failed.is_empty());
            assert_eq!(fs::read(&resolved).unwrap(), DATA);
        }
        fs::write(&resolved, b"edited").unwrap();
        let events = f
            .events(EngineCommand::Undo {
                snapshot_id: r.snapshot_id.unwrap(),
            })
            .await;
        assert!(
            matches!(events.as_slice(),[..,Event::Report(r),Event::Error(_)] if r.failed[0].kind==FailureKind::UndoConflict)
        );
        assert_eq!(fs::read(resolved).unwrap(), b"edited");
    }
}

#[tokio::test]
async fn retirement_ids_use_the_installed_filename() {
    let f = Fixture::new("good", &["a"]);
    let p = f.plan(f.request("source")).await;
    let [download, delete] = p.actions.as_slice() else {
        panic!()
    };
    assert!(matches!(download.kind, ActionKind::Download { .. }));
    assert_eq!(download.id, "mod:a.jar");
    assert_eq!(delete.id, "retire:a.jar");
    assert_eq!(delete.kind, ActionKind::Delete);
    assert_eq!(delete.destination, download.source);
}

#[tokio::test]
async fn keep_both_replaces_a_renamed_destination_mod() {
    let f = Fixture::new("good", &["a"]);
    fs::copy(f.path("source/mods/a.jar"), f.path("target/mods/older.jar")).unwrap();
    let before = tree(&f.path("target/mods"));
    let mut req = f.request("target");
    req.conflict_policy = ConflictPolicy::KeepBoth;
    let p = f.plan(req).await;
    assert_eq!(p.request.conflict_policy, ConflictPolicy::Overwrite);
    assert_eq!(p.actions.len(), 2);
    assert!(matches!(p.actions[0].kind, ActionKind::Download { .. }));
    assert_eq!(p.actions[1].kind, ActionKind::Delete);
    assert_ne!(p.actions[0].source, p.actions[1].destination);
    assert_eq!(p.actions[1].destination, Path::new("mods/older.jar"));
    let r = f.run(p, false).await;
    assert_eq!(tree(&f.path("target/mods")).len(), 1);
    assert!(!f.path("target/mods/older.jar").exists());
    f.undo(r).await;
    assert_eq!(tree(&f.path("target/mods")), before);
}

#[path = "support/stage3.rs"]
mod stage3;

#[tokio::test]
async fn in_place_overwrite_pairs_by_adjacency_and_exact_path() {
    let f = Fixture::new("mixed", &["a", "b", "c", "d"]);
    let mods = f.path("source/mods");
    let before = tree(&mods);
    let mut plan = f.plan(f.request("source")).await;
    assert_eq!(plan.request.include, [Category::Mods]);
    assert_eq!(plan.request.conflict_policy, ConflictPolicy::Overwrite);
    let mut pair = None;
    let mut downloads = vec![];
    for (i, action) in plan.actions.iter().enumerate() {
        assert_eq!(action.category, Category::Mods);
        assert!(action.selected);
        if action.kind == ActionKind::Delete {
            continue;
        }
        assert!(matches!(action.kind, ActionKind::Download { .. }));
        downloads.push(action.source.clone());
        let deletes: Vec<_> = plan
            .actions
            .iter()
            .enumerate()
            .filter(|(_, a)| a.kind == ActionKind::Delete && a.destination == action.source)
            .map(|(j, _)| j)
            .collect();
        if action.source == Path::new("mods/b.jar") {
            assert_eq!(action.destination, action.source);
            assert!(deletes.is_empty());
            assert!(!plan
                .actions
                .get(i + 1)
                .is_some_and(|a| a.kind == ActionKind::Delete));
        } else {
            assert_ne!(action.source, action.destination);
            assert_eq!(deletes, [i + 1]);
            if action.source == Path::new("mods/c.jar") {
                pair = Some(i);
            }
        }
    }
    downloads.sort();
    assert_eq!(
        downloads,
        ["a", "b", "c", "d"].map(|id| PathBuf::from(format!("mods/{id}.jar")))
    );
    assert_eq!(plan.actions.len(), 7);
    let i = pair.unwrap();
    plan.actions[i].selected = false;
    let events = f
        .events(EngineCommand::Execute {
            plan: plan.clone(),
            continue_on_error: true,
        })
        .await;
    assert!(
        matches!(events.as_slice(),[Event::Started{..},Event::Error(EngineError::Failed(reason))] if reason.contains("orphaned Delete") && reason.contains("c.jar")),
        "{events:?}"
    );
    assert!(!f.path("store").exists());
    assert_eq!(tree(&mods), before);

    plan.actions[i + 1].selected = false;
    let report = f.run(plan, false).await;
    assert!(report.failed.is_empty());
    assert_eq!(report.completed.len(), 5);
    assert_eq!(
        fs::read(mods.join("c.jar")).unwrap(),
        before[&mods.join("c.jar")]
    );
    assert!(!mods.join("c-next.jar").exists());
    assert_eq!(fs::read(mods.join("b.jar")).unwrap(), DATA);
    for name in ["a", "d"] {
        assert!(!mods.join(format!("{name}.jar")).exists());
        assert_eq!(
            fs::read(mods.join(format!("{name}-next.jar"))).unwrap(),
            DATA
        );
    }
    f.undo(report).await;
    assert_eq!(tree(&mods), before);
}

#[tokio::test]
async fn snapshot_lists_new_prism_game_root_and_undo_uses_registered_parent() {
    let f = Fixture::new("good", &["a"]);
    let mut req = f.request("target");
    req.to = Destination::NewInstance {
        name: "snapshot-game".into(),
        version: version(),
        loader: Loader::Fabric,
        launcher: Launcher::Prism,
    };
    let plan = f.plan(req).await;
    let result = f.run(plan, false).await;
    assert!(result.failed.is_empty());
    let events = f.events(EngineCommand::ListSnapshots).await;
    let [Event::Snapshots(rows), Event::Completed] = events.as_slice() else {
        panic!("{events:?}");
    };
    let [snapshot] = rows.as_slice() else {
        panic!("{rows:?}");
    };
    let root = f
        .path("new/snapshot-game/.minecraft")
        .canonicalize()
        .unwrap();
    assert_eq!(Some(&snapshot.id), result.snapshot_id.as_ref());
    assert_eq!(snapshot.destination_root.as_ref(), Some(&root));
    assert!(snapshot.created_new_instance);
    assert!(snapshot.can_undo);
    f.undo(result).await;
    assert!(!f.path("new/snapshot-game").exists());
}
