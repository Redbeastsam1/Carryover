use carryover_types::*;
use engine::{Engine, RealEngine};
use providers::{Http, Response};
use serde_json::{json, Value};
use std::{
    fs::{self, File},
    io::Write,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
};
use zip::{write::SimpleFileOptions, ZipWriter};

struct Fake {
    calls: Arc<AtomicUsize>,
    hash: String,
}

impl Http for Fake {
    async fn post(&self, url: &str, _agent: &str, body: &Value) -> Result<Response, EngineError> {
        assert_eq!(body["hashes"], json!([self.hash]));
        let version = match self.calls.fetch_add(1, Ordering::SeqCst) {
            0 => {
                assert!(url.ends_with("/version_files"));
                "1"
            }
            1 => {
                assert!(url.ends_with("/version_files/update"));
                assert_eq!(body["loaders"], json!(["fabric"]));
                assert_eq!(body["game_versions"], json!(["1.21.1"]));
                "2"
            }
            _ => panic!("unexpected HTTP request"),
        };
        Ok(Response {
            status: 200,
            remaining: None,
            reset_seconds: None,
            retry_after: None,
            body: json!({(self.hash.clone()):{"project_id":"example","id":version,"version_number":version,"files":[
                {"primary":true,"filename":"map-next.jar","url":"https://example.invalid/map-next.jar","hashes":{"sha512":"f".repeat(128)}}
            ]}}),
        })
    }
}

fn release(name: &str) -> McVersion {
    McVersion {
        release: name.into(),
        data_version: None,
    }
}

#[tokio::test]
async fn real_archive_to_mock_http() {
    let root = tempfile::tempdir().unwrap();
    let mods = root.path().join("mods");
    fs::create_dir(&mods).unwrap();
    let path = mods.join("地図.jar");
    let mut jar = ZipWriter::new(File::create(&path).unwrap());
    jar.start_file("fabric.mod.json", SimpleFileOptions::default())
        .unwrap();
    jar.write_all(br#"{"id":"map","name":"Map","version":"1"}"#)
        .unwrap();
    jar.finish().unwrap();
    let original = fs::read(&path).unwrap();
    fs::write(mods.join("bad.jar"), "corrupt").unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let instance = Instance {
        id: "a".into(),
        name: "A".into(),
        root: root.path().to_owned(),
        launcher: Launcher::Prism,
        loader: Loader::Fabric,
        version: release("1.20"),
    };
    let engine = RealEngine::with_http(
        vec![instance],
        Fake {
            calls: calls.clone(),
            hash: scanner::read_jar(&path).unwrap().sha512,
        },
    );
    let mut missing = engine.submit(EngineCommand::Mods {
        instance: "../unknown".into(),
    });
    assert!(matches!(
        missing.recv().await,
        Some(Event::Error(EngineError::UnknownInstance(_)))
    ));
    assert!(missing.recv().await.is_none());
    let (event, files) = engine
        .query_with_files(EngineCommand::Mods {
            instance: "a".into(),
        })
        .await
        .unwrap();
    assert!(matches!(event,Event::Mods(rows) if rows.len()==files.len()));
    assert_eq!(files, [path.clone(), mods.join("bad.jar")]);
    let mut local = engine.submit(EngineCommand::Mods {
        instance: "a".into(),
    });
    assert!(matches!(local.recv().await,Some(Event::Mods(rows)) if rows.len()==2));
    assert_eq!(local.recv().await, Some(Event::Completed));
    assert_eq!(calls.load(Ordering::SeqCst), 0);

    let mut stream = engine.submit(EngineCommand::CheckModUpdates {
        release_channel: Default::default(),
        kind: Default::default(),
        instance: "a".into(),
        target_version: release("1.21.1"),
    });
    let Some(Event::Mods(rows)) = stream.recv().await else {
        panic!("expected mod list")
    };
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].id, "map");
    assert_eq!(rows[0].installed, "1");
    assert_eq!(rows[0].file_name, "地図.jar");
    assert_eq!(rows[0].project_id.as_deref(), Some("example"));
    assert_eq!(rows[0].installed_version_id.as_deref(), Some("1"));
    assert_eq!(
        rows[0].status,
        UpdateStatus::Available {
            version: "2".into(),
            version_id: "2".into(),
            file_name: "map-next.jar".into(),
            url: "https://example.invalid/map-next.jar".into(),
            sha512: "f".repeat(128)
        }
    );
    assert_eq!(rows[1].name, "bad.jar");
    assert_eq!(rows[1].file_name, "bad.jar");
    assert_eq!(rows[1].id, "bad.jar");
    assert_eq!(rows[1].project_id, None);
    assert_eq!(rows[1].installed_version_id, None);
    assert!(matches!(&rows[1].status,UpdateStatus::Unreadable{reason} if !reason.is_empty()));
    assert_eq!(stream.recv().await, Some(Event::Completed));
    assert!(stream.recv().await.is_none());
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    assert_eq!(fs::read(path).unwrap(), original);
    assert_eq!(fs::read_dir(mods).unwrap().count(), 2);
}
