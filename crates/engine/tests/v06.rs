use carryover_types::*;
use engine::{Engine, RealEngine};
use flate2::{write::GzEncoder, Compression};
use providers::{Http, Response, VERSION_MANIFEST_URL};
use serde_json::{json, Value};
use std::{
    fs,
    io::Write,
    path::Path,
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Arc,
    },
    time::Duration,
};

struct FakeState {
    calls: AtomicUsize,
    fail: AtomicBool,
    manifest: Value,
}

#[derive(Clone)]
struct FakeHttp(Arc<FakeState>);

impl FakeHttp {
    fn new(manifest: Value) -> Self {
        Self(Arc::new(FakeState {
            calls: AtomicUsize::new(0),
            fail: AtomicBool::new(false),
            manifest,
        }))
    }
}

impl Http for FakeHttp {
    async fn get_json(&self, url: &str, _agent: &str) -> Result<Response, EngineError> {
        assert_eq!(url, VERSION_MANIFEST_URL);
        self.0.calls.fetch_add(1, Ordering::SeqCst);
        if self.0.fail.load(Ordering::SeqCst) {
            return Err(EngineError::Failed("offline".into()));
        }
        Ok(Response {
            status: 200,
            remaining: None,
            reset_seconds: None,
            retry_after: None,
            body: self.0.manifest.clone(),
        })
    }

    async fn post(&self, _url: &str, _agent: &str, _body: &Value) -> Result<Response, EngineError> {
        unreachable!("no modrinth POST expected in v06 tests")
    }
}

fn nbt_string(buf: &mut Vec<u8>, s: &str) {
    let bytes = s.as_bytes();
    buf.extend_from_slice(&(bytes.len() as u16).to_be_bytes());
    buf.extend_from_slice(bytes);
}

fn write_world(root: &Path, folder: &str, release: &str, data_version: i32) {
    let mut raw = Vec::new();
    raw.push(10); // Root TAG_Compound
    nbt_string(&mut raw, "");
    raw.push(10); // Data TAG_Compound
    nbt_string(&mut raw, "Data");
    raw.push(3); // DataVersion TAG_Int
    nbt_string(&mut raw, "DataVersion");
    raw.extend_from_slice(&data_version.to_be_bytes());
    raw.push(10); // Version TAG_Compound
    nbt_string(&mut raw, "Version");
    raw.push(8); // Name TAG_String
    nbt_string(&mut raw, "Name");
    nbt_string(&mut raw, release);
    raw.push(0); // End Version
    raw.push(0); // End Data
    raw.push(0); // End Root

    let mut gz = GzEncoder::new(Vec::new(), Compression::fast());
    gz.write_all(&raw).unwrap();
    let path = root.join("saves").join(folder).join("level.dat");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, gz.finish().unwrap()).unwrap();
}

async fn collect(engine: &dyn Engine, cmd: EngineCommand) -> Vec<Event> {
    let mut rx = engine.submit(cmd);
    let mut out = Vec::new();
    while let Some(ev) = rx.recv().await {
        out.push(ev);
    }
    out
}

fn instance(id: &str, root: &Path, release: &str) -> Instance {
    Instance {
        id: id.into(),
        name: id.into(),
        root: root.to_owned(),
        launcher: Launcher::Folder,
        loader: Loader::Fabric,
        version: McVersion {
            release: release.into(),
            data_version: None,
        },
    }
}

#[tokio::test]
async fn versions_uses_manifest_cache_world_map_and_instance_fallback() {
    let tmp = tempfile::tempdir().unwrap();
    let inst_root = tmp.path().join("inst");
    write_world(&inst_root, "Alpha", "26.5-custom", 5999);
    let cache = tmp.path().join("cache/mojang.json");
    let http = FakeHttp::new(json!({
        "latest": { "release": "26.4", "snapshot": "26.5-custom" },
        "versions": [
            { "id": "26.5-custom", "type": "snapshot" },
            { "id": "26.4", "type": "release" },
            { "id": "1.21.99-unverified", "type": "release" },
            { "id": "a1.0.0", "type": "old_alpha" }
        ]
    }));
    let engine = RealEngine::with_http(
        vec![
            instance("known", &inst_root, "26.4"),
            instance("unk", &tmp.path().join("unk"), "unknown"),
        ],
        http.clone(),
    )
    .with_version_cache_ttl(Some(cache.clone()), Duration::from_secs(3600));

    let events = collect(&engine, EngineCommand::ListMinecraftVersions).await;
    let [Event::MinecraftVersions(list), Event::Completed] = events.as_slice() else {
        panic!("unexpected events: {events:?}");
    };
    assert_eq!(list.len(), 3);
    assert_eq!(list[0].version.release, "26.5-custom");
    assert_eq!(list[0].version.data_version, Some(5999));
    assert_eq!(list[0].kind, VersionKind::Snapshot);
    assert_eq!(list[1].version.release, "26.4");
    assert_eq!(list[1].version.data_version, Some(5136));
    assert_eq!(list[1].kind, VersionKind::Release);
    assert_eq!(list[2].version.release, "1.21.99-unverified");
    assert_eq!(list[2].version.data_version, None);
    assert_eq!(http.0.calls.load(Ordering::SeqCst), 1);

    // Offline with fresh cache uses disk cache without hitting HTTP.
    http.0.fail.store(true, Ordering::SeqCst);
    let cached = collect(&engine, EngineCommand::ListMinecraftVersions).await;
    assert!(
        matches!(cached.as_slice(), [Event::MinecraftVersions(v), Event::Completed] if v.len() == 3)
    );
    assert_eq!(http.0.calls.load(Ordering::SeqCst), 1);

    // Offline without cache falls back to known instance versions (with curated DataVersion).
    fs::remove_file(&cache).unwrap();
    let fallback = collect(&engine, EngineCommand::ListMinecraftVersions).await;
    let [Event::MinecraftVersions(fb), Event::Completed] = fallback.as_slice() else {
        panic!("unexpected fallback events: {fallback:?}");
    };
    assert_eq!(fb.len(), 1);
    assert_eq!(fb[0].version.release, "26.4");
    assert_eq!(fb[0].version.data_version, Some(5136));
    assert_eq!(fb[0].kind, VersionKind::Release);

    // Offline with no cache and no known instances returns a clear error.
    let empty_engine = RealEngine::with_http(vec![], http.clone()).with_version_cache(None);
    let err = collect(&empty_engine, EngineCommand::ListMinecraftVersions).await;
    assert!(matches!(
        err.as_slice(),
        [Event::Error(EngineError::Failed(_))]
    ));
}

#[tokio::test]
async fn detect_command_exposes_nonempty_categories_only() {
    let tmp = tempfile::tempdir().unwrap();
    let src = tmp.path().join("src");
    write_world(&src, "Meadow", "1.21.4", 4189);
    fs::write(src.join("options.txt"), b"version:4189\n").unwrap();

    let engine = RealEngine::with_http(
        vec![instance("src", &src, "1.21.4")],
        FakeHttp::new(json!({})),
    );
    let events = collect(
        &engine,
        EngineCommand::Detect {
            instance: "src".into(),
        },
    )
    .await;
    let [Event::Detected(cats), Event::Completed] = events.as_slice() else {
        panic!("unexpected detect events: {events:?}");
    };
    assert_eq!(cats.len(), 2);
    assert_eq!(cats[0].category, Category::Worlds);
    assert_eq!(cats[0].entries, 1);
    assert_eq!(cats[0].files, 1);
    assert_eq!(cats[1].category, Category::Options);
    assert_eq!(cats[1].entries, 1);

    let unknown = collect(
        &engine,
        EngineCommand::Detect {
            instance: "missing".into(),
        },
    )
    .await;
    assert_eq!(
        unknown,
        [Event::Error(EngineError::UnknownInstance("missing".into()))]
    );
}

#[tokio::test]
async fn compatibility_warnings_populate_entries_and_cap_at_fifty_per_category() {
    let tmp = tempfile::tempdir().unwrap();
    let src = tmp.path().join("src");
    let dst = tmp.path().join("dst");
    fs::create_dir_all(src.join("config")).unwrap();
    fs::create_dir_all(&dst).unwrap();
    for i in 0..53 {
        fs::write(src.join(format!("config/c-{i:02}.toml")), b"x").unwrap();
    }
    write_world(&src, "MyWorld", "1.21.4", 4189);

    let engine = RealEngine::with_http(
        vec![
            instance("src", &src, "1.21.4"),
            instance("dst", &dst, "unverified-target"),
        ],
        FakeHttp::new(json!({})),
    );
    let events = collect(
        &engine,
        EngineCommand::Plan(PlanRequest {
            release_channel: Default::default(),
            mod_selection: None,
            server_remap: Default::default(),
            from: "src".into(),
            to: Destination::Existing("dst".into()),
            target_version: None,
            conflict_policy: ConflictPolicy::Overwrite,
            include: vec![Category::Worlds, Category::ModConfigs],
        }),
    )
    .await;
    let Some(Event::PlanReady(plan)) = events.iter().find(|e| matches!(e, Event::PlanReady(_)))
    else {
        panic!("missing plan: {events:?}");
    };

    // Unverified target keeps data_version None and emits per-entry world warning.
    assert!(plan.warnings.contains(&Warning::ReviewCompatibility {
        category: Category::Worlds,
        entry: Some("MyWorld".into()),
    }));

    // 53 config files -> 50 per-entry warnings (relative to config/) + 1 category-level remainder.
    let cfg_warnings: Vec<_> = plan
        .warnings
        .iter()
        .filter_map(|w| match w {
            Warning::ReviewCompatibility {
                category: Category::ModConfigs,
                entry,
            } => Some(entry.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(cfg_warnings.len(), 51);
    assert_eq!(cfg_warnings.iter().filter(|e| e.is_some()).count(), 50);
    assert_eq!(cfg_warnings.iter().filter(|e| e.is_none()).count(), 1);
    assert!(cfg_warnings[0]
        .as_deref()
        .is_some_and(|s| !s.starts_with("config/")));
}

#[tokio::test]
async fn in_place_mods_plan_refuses_mismatched_target_version() {
    let tmp = tempfile::tempdir().unwrap();
    let src = tmp.path().join("src");
    fs::create_dir_all(src.join("mods")).unwrap();
    let engine = RealEngine::with_http(
        vec![instance("src", &src, "1.21.4")],
        FakeHttp::new(json!({})),
    );
    let events = collect(
        &engine,
        EngineCommand::Plan(PlanRequest {
            release_channel: Default::default(),
            mod_selection: None,
            server_remap: Default::default(),
            from: "src".into(),
            to: Destination::Existing("src".into()),
            target_version: Some(McVersion {
                release: "26.4".into(),
                data_version: Some(5136),
            }),
            conflict_policy: ConflictPolicy::Overwrite,
            include: vec![Category::Mods],
        }),
    )
    .await;
    assert!(
        matches!(
            events.as_slice(),
            [Event::Error(EngineError::Failed(reason))]
                if reason.contains("1.21.4") && reason.contains("26.4")
        ),
        "unexpected events: {events:?}"
    );
}

#[tokio::test]
async fn world_data_version_preferred_over_curated_table_on_mismatch() {
    let tmp = tempfile::tempdir().unwrap();
    let inst_root = tmp.path().join("inst");
    write_world(&inst_root, "CustomWorld", "26.4", 5999);
    let http = FakeHttp::new(json!({
        "latest": { "release": "26.4", "snapshot": "26.4" },
        "versions": [
            { "id": "26.4", "type": "release" }
        ]
    }));
    let engine = RealEngine::with_http(vec![instance("src", &inst_root, "26.4")], http);
    let events = collect(&engine, EngineCommand::ListMinecraftVersions).await;
    let [Event::MinecraftVersions(list), Event::Completed] = events.as_slice() else {
        panic!("unexpected events: {events:?}");
    };
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].version.release, "26.4");
    assert_eq!(list[0].version.data_version, Some(5999));
}
