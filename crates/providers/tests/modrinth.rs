use carryover_types::*;
use providers::*;
use serde_json::{json, Value};
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::time::Instant;

type Call = (String, Value, Instant);

#[derive(Clone, Default)]
struct Fake {
    replies: Arc<Mutex<VecDeque<Response>>>,
    calls: Arc<Mutex<Vec<Call>>>,
}

impl Http for Fake {
    async fn post(&self, url: &str, agent: &str, body: &Value) -> Result<Response, EngineError> {
        assert!(agent.contains("Carryover/") && agent.contains("Minecraft"));
        assert!(agent.contains(env!("CARGO_PKG_VERSION")));
        assert!(agent.contains(env!("CARGO_PKG_REPOSITORY")));
        self.calls
            .lock()
            .unwrap()
            .push((url.into(), body.clone(), Instant::now()));
        Ok(self
            .replies
            .lock()
            .unwrap()
            .pop_front()
            .expect("unexpected request"))
    }
}

fn response(status: u16, body: Value) -> Response {
    Response {
        status,
        remaining: None,
        reset_seconds: None,
        retry_after: None,
        body,
    }
}

fn target() -> Instance {
    Instance {
        id: "folder".into(),
        name: "local".into(),
        root: "private".into(),
        loader: Loader::NeoForge,
        launcher: Launcher::Folder,
        version: McVersion {
            release: "1.21.1".into(),
            data_version: None,
        },
    }
}

#[tokio::test(start_paused = true)]
async fn matches_by_hash_and_version_id() {
    let fake = Fake::default();
    let hashes: Vec<String> = ["a", "b", "c", "d", "a"].map(|v| v.repeat(128)).into();
    let v = |id: &str| {
        json!({"id":id,"project_id":"p","version_number":"2.0","files":[
            {"filename":"sources.jar","primary":false,"url":"https://example.invalid/src","hashes":{"sha512":"b".repeat(128)}},
            {"filename":"primary.jar","primary":true,"url":"https://example.invalid/mod","hashes":{"sha512":"c".repeat(128)}}
        ]})
    };
    fake.replies.lock().unwrap().extend([
        response(
            200,
            json!({
                (hashes[2].clone()): v("1"),
                (hashes[0].clone()): v("1"),
                (hashes[1].clone()): v("2")
            }),
        ),
        response(
            200,
            json!({
                (hashes[1].clone()): v("2"),
                (hashes[0].clone()): v("2")
            }),
        ),
    ]);
    let client = ModrinthClient::new(fake.clone()).with_hashes(hashes.clone());
    let item = ModInfo {
        file_name: "local.jar".into(),
        project_id: None,
        installed_version_id: None,
        id: "test".into(),
        name: "Test".into(),
        installed: "local".into(),
        status: UpdateStatus::Unknown,
    };
    let installed = vec![item; 5];
    let rows = client.updates(&target(), &installed).await.unwrap();
    assert_eq!(
        rows[0].status,
        UpdateStatus::Available {
            version: "2.0".into(),
            version_id: "2".into(),
            file_name: "primary.jar".into(),
            url: "https://example.invalid/mod".into(),
            sha512: "c".repeat(128)
        }
    );
    assert_eq!(rows[0].file_name, "local.jar");
    for row in &rows[..3] {
        assert_eq!(row.project_id.as_deref(), Some("p"));
    }
    assert_eq!(rows[0].installed_version_id.as_deref(), Some("1"));
    assert_eq!(rows[1].installed_version_id.as_deref(), Some("2"));
    assert_eq!(rows[3].project_id, None);
    assert_eq!(rows[3].installed_version_id, None);
    assert_eq!(rows[1].status, UpdateStatus::Current);
    assert!(matches!(
        rows[2].status,
        UpdateStatus::NoBuildForTarget { .. }
    ));
    assert_eq!(rows[3].status, UpdateStatus::Unknown);
    assert_eq!(rows[4], rows[0]);
    let calls = fake.calls.lock().unwrap();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0].0, "https://api.modrinth.com/v2/version_files");
    assert_eq!(
        calls[0].1,
        json!({"algorithm":"sha512","hashes":hashes[..4]})
    );
    assert_eq!(
        calls[1].0,
        "https://api.modrinth.com/v2/version_files/update"
    );
    assert_eq!(
        calls[1].1,
        json!({"algorithm":"sha512","hashes":hashes[..4],"loaders":["neoforge"],"game_versions":["1.21.1"],"version_types":["release"]})
    );
}

#[tokio::test(start_paused = true)]
async fn batching_and_limits() {
    let fake = Fake::default();
    fake.replies.lock().unwrap().extend([
        Response {
            retry_after: Some(3),
            ..response(429, Value::Null)
        },
        Response {
            remaining: Some(0),
            reset_seconds: Some(7),
            ..response(200, json!({}))
        },
        response(200, json!({})),
    ]);
    let client = ModrinthClient::new(fake.clone());
    assert!(client.lookup().await.unwrap().is_empty());
    client
        .with_hashes((0..101).map(|i| format!("{i:0128x}")).collect())
        .lookup()
        .await
        .unwrap();
    let calls = fake.calls.lock().unwrap();
    assert_eq!(calls[0].1, calls[1].1);
    assert_eq!(calls[0].1["hashes"].as_array().unwrap().len(), 100);
    assert_eq!(calls[2].1["hashes"].as_array().unwrap().len(), 1);
    assert!(calls[1].2 - calls[0].2 >= Duration::from_secs(3));
    assert!(calls[2].2 - calls[1].2 >= Duration::from_secs(7));
}

#[tokio::test(start_paused = true)]
async fn bounded_retry_and_errors() {
    let fake = Fake::default();
    fake.replies
        .lock()
        .unwrap()
        .extend((0..4).map(|_| response(429, Value::Null)));
    let client = ModrinthClient::new(fake.clone()).with_hashes(vec!["a".repeat(128)]);
    assert!(client.lookup().await.is_err());
    assert_eq!(fake.calls.lock().unwrap().len(), 4);
    for reply in [response(500, Value::Null), response(200, json!({"bad":{}}))] {
        fake.replies.lock().unwrap().push_back(reply);
        assert!(client.lookup().await.is_err());
    }
    let calls = fake.calls.lock().unwrap();
    for (i, pair) in calls.windows(2).take(3).enumerate() {
        assert!(pair[1].2 - pair[0].2 >= Duration::from_secs(1 << i));
    }
}

struct Cdn(std::sync::atomic::AtomicUsize);
impl Http for Cdn {
    async fn post(&self, _: &str, _: &str, _: &Value) -> Result<Response, EngineError> {
        panic!("unexpected metadata lookup")
    }
    async fn get(&self, url: &str, agent: &str) -> Result<DownloadResponse, EngineError> {
        assert!(agent.contains("Carryover/"));
        let call = self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        if url.ends_with("slow") {
            tokio::time::sleep(Duration::from_secs(95)).await;
        }
        if url.ends_with("timeout") {
            std::future::pending::<()>().await
        }
        Ok(DownloadResponse {
            status: if call == 0 { 429 } else { 200 },
            remaining: None,
            reset_seconds: None,
            retry_after: Some(3),
            length: Some(1),
            body: DownloadBody::Chunks(vec![Ok(vec![7])]),
        })
    }
}

#[tokio::test(start_paused = true)]
async fn download_rate_gate_and_timeout() {
    let c = ModrinthClient::new(Cdn(0.into()));
    let start = Instant::now();
    let (tx, mut rx) = tokio::sync::mpsc::channel(1);
    c.download("https://cdn.modrinth.com/file", tx)
        .await
        .unwrap();
    assert_eq!(rx.recv().await, Some(vec![7]));
    assert!(start.elapsed() >= Duration::from_secs(3));
    let (tx, _rx) = tokio::sync::mpsc::channel(1);
    assert!(c
        .download("https://cdn.modrinth.com/timeout", tx)
        .await
        .is_err());
    assert!(start.elapsed() >= Duration::from_secs(33));
}

#[tokio::test(start_paused = true)]
async fn slow_cdn_uses_per_jar_budget() {
    let c = ModrinthClient::new(Cdn(1.into()));
    for (size, ok) in [
        (1, false),
        (40 * 1024 * 1024, true),
        (MAX_JAR_BYTES + 1, false),
    ] {
        let (tx, _rx) = tokio::sync::mpsc::channel(1);
        assert_eq!(
            c.download_sized("https://cdn.modrinth.com/slow", size, tx)
                .await
                .is_ok(),
            ok
        );
    }
}

#[tokio::test]
async fn release_filter_finds_older_stable_build_when_newest_is_beta() {
    #[derive(Clone)]
    struct Releases;

    impl Http for Releases {
        async fn post(&self, url: &str, _: &str, body: &Value) -> Result<Response, EngineError> {
            let hash = "a".repeat(128);
            let catalog = [("latest-beta", "beta"), ("older-release", "release")];
            let (id, channel) = if url.ends_with("/update") {
                catalog
                    .into_iter()
                    .find(|(_, channel)| {
                        body["version_types"]
                            .as_array()
                            .is_none_or(|types| types.iter().any(|value| value == channel))
                    })
                    .unwrap()
            } else {
                ("installed", "release")
            };
            Ok(response(
                200,
                json!({(hash): {
                    "id": id, "project_id": "p", "version_number": id, "version_type": channel,
                    "files": [{
                        "primary": true, "filename": "mod.jar", "url": "https://cdn.modrinth.com/mod.jar",
                        "hashes": { "sha512": "b".repeat(128) }
                    }]
                }}),
            ))
        }
    }
    let row = ModInfo {
        file_name: "mod.jar".into(),
        project_id: None,
        installed_version_id: None,
        id: "mod".into(),
        name: "Mod".into(),
        installed: "installed".into(),
        status: UpdateStatus::Unknown,
    };
    for (channel, expected) in [
        (ReleaseChannel::Release, "older-release"),
        (ReleaseChannel::Beta, "latest-beta"),
    ] {
        let rows = ModrinthClient::new(Releases)
            .with_hashes(vec!["a".repeat(128)])
            .with_release_channel(channel)
            .updates(&target(), std::slice::from_ref(&row))
            .await
            .unwrap();
        assert!(
            matches!(&rows[0].status, UpdateStatus::Available { version_id, .. } if version_id == expected)
        );
    }
}
