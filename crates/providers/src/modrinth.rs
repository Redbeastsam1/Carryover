//! Modrinth v2. Only archive hashes and compatibility filters leave the client.
use super::{Modrinth, Provider};
use carryover_types::{EngineError, Instance, Loader, ModInfo, UpdateStatus};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{collections::HashMap, future::Future, sync::Arc, time::Duration};
use tokio::{
    sync::Mutex,
    time::{sleep_until, Instant},
};

const AGENT: &str = concat!(
    "Carryover/",
    env!("CARGO_PKG_VERSION"),
    " (Minecraft desktop mod updater, ",
    env!("CARGO_PKG_REPOSITORY"),
    ")"
);
const BATCH: usize = 100;
const LOOKUP: &str = "https://api.modrinth.com/v2/version_files";
const UPDATE: &str = "https://api.modrinth.com/v2/version_files/update";

#[derive(Debug)]
pub struct Response {
    pub status: u16,
    pub remaining: Option<u64>,
    pub reset_seconds: Option<u64>,
    pub retry_after: Option<u64>,
    pub body: Value,
}

pub trait Http: Send + Sync + 'static {
    fn post(
        &self,
        url: &str,
        user_agent: &str,
        body: &Value,
    ) -> impl Future<Output = Result<Response, EngineError>> + Send;
}

pub struct RustlsHttp(reqwest::Client);

fn failure(error: impl std::fmt::Display) -> EngineError {
    EngineError::Failed(format!("Modrinth: {error}"))
}

impl RustlsHttp {
    pub fn new() -> Result<Self, EngineError> {
        reqwest::Client::builder()
            .https_only(true)
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(30))
            .build()
            .map(Self)
            .map_err(failure)
    }
}

impl Http for RustlsHttp {
    async fn post(
        &self,
        url: &str,
        user_agent: &str,
        body: &Value,
    ) -> Result<Response, EngineError> {
        let response = self
            .0
            .post(url)
            .header(reqwest::header::USER_AGENT, user_agent)
            .json(body)
            .send()
            .await
            .map_err(failure)?;
        let number = |key: &str| response.headers().get(key)?.to_str().ok()?.parse().ok();
        Ok(Response {
            status: response.status().as_u16(),
            remaining: number("x-ratelimit-remaining"),
            reset_seconds: number("x-ratelimit-reset"),
            retry_after: number("retry-after"),
            body: if response.status().is_success() {
                response.json().await.map_err(failure)?
            } else {
                Value::Null
            },
        })
    }
}

#[derive(Debug, Deserialize)]
pub struct Version {
    pub id: String,
    pub project_id: String,
    pub version_number: String,
    #[serde(default)]
    pub files: Vec<VersionFile>,
}

#[derive(Debug, Deserialize)]
pub struct VersionFile {
    pub primary: bool,
    pub filename: String,
    pub url: String,
    pub hashes: FileHashes,
}

#[derive(Debug, Deserialize)]
pub struct FileHashes {
    pub sha512: String,
}

impl Version {
    fn available(&self) -> UpdateStatus {
        let Some(primary) = self.files.iter().find(|file| file.primary) else {
            return UpdateStatus::Unknown;
        };
        if primary.filename.is_empty()
            || primary.url.is_empty()
            || !valid_hash(&primary.hashes.sha512)
        {
            return UpdateStatus::Unknown;
        }
        UpdateStatus::Available {
            version: self.version_number.clone(),
            version_id: self.id.clone(),
            file_name: primary.filename.clone(),
            url: primary.url.clone(),
            sha512: primary.hashes.sha512.clone(),
        }
    }
}

fn valid_hash(hash: &str) -> bool {
    hash.len() == 128 && hash.bytes().all(|b| b.is_ascii_hexdigit())
}
pub type Versions = HashMap<String, Version>;

pub struct ModrinthClient<H = RustlsHttp> {
    http: Arc<H>,
    next: Arc<Mutex<Instant>>,
    hashes: Vec<String>,
}

impl<H: Http> ModrinthClient<H> {
    pub fn new(http: H) -> Self {
        Self {
            http: Arc::new(http),
            next: Arc::new(Mutex::new(Instant::now())),
            hashes: vec![],
        }
    }

    /// Bind one SHA-512 per installed row in scanner order. Duplicate hashes
    /// (multi-mod archives) share a lookup. All bindings share the rate gate.
    pub fn with_hashes(&self, hashes: Vec<String>) -> Self {
        Self {
            http: self.http.clone(),
            next: self.next.clone(),
            hashes,
        }
    }

    async fn request(&self, url: &str, body: Value) -> Result<Versions, EngineError> {
        // Serialize requests so concurrent checks observe the last response's budget.
        let mut next = self.next.lock().await;
        for attempt in 0..=3 {
            sleep_until(*next).await;
            let response = self.http.post(url, AGENT, &body).await?;
            let limited = response.status == 429;
            if limited || response.remaining == Some(0) {
                let wait = response
                    .retry_after
                    .into_iter()
                    .chain(response.reset_seconds)
                    .max()
                    .unwrap_or(if limited { 1 << attempt } else { 60 })
                    .max(1);
                *next = Instant::now()
                    .checked_add(Duration::from_secs(wait))
                    .ok_or_else(|| failure("invalid rate limit"))?;
            }
            if limited {
                continue;
            }
            if !(200..300).contains(&response.status) {
                return Err(failure(format!("HTTP {}", response.status)));
            }
            return serde_json::from_value(response.body).map_err(failure);
        }
        Err(failure("rate limited after four attempts"))
    }

    pub async fn lookup(&self) -> Result<Versions, EngineError> {
        self.batches(None).await
    }

    pub async fn latest(&self, target: &Instance) -> Result<Versions, EngineError> {
        self.batches(Some(target)).await
    }

    async fn batches(&self, target: Option<&Instance>) -> Result<Versions, EngineError> {
        let mut hashes: Vec<_> = self.hashes.iter().collect();
        hashes.sort_unstable();
        hashes.dedup();
        if hashes.iter().any(|h| !valid_hash(h)) {
            return Err(failure("invalid SHA-512"));
        }
        let mut versions = Versions::new();
        for batch in hashes.chunks(BATCH) {
            let mut body = json!({"algorithm":"sha512","hashes":batch});
            let url = if let Some(instance) = target {
                let loader = match instance.loader {
                    Loader::Fabric => "fabric",
                    Loader::Quilt => "quilt",
                    Loader::Forge => "forge",
                    Loader::NeoForge => "neoforge",
                    Loader::Unknown | Loader::Vanilla => {
                        return Err(failure("a mod loader is required"))
                    }
                };
                body["loaders"] = json!([loader]);
                body["game_versions"] = json!([instance.version.release]);
                UPDATE
            } else {
                LOOKUP
            };
            versions.extend(self.request(url, body).await?);
        }
        Ok(versions)
    }
}

impl<H: Http> Modrinth for ModrinthClient<H> {}
impl<H: Http> Provider for ModrinthClient<H> {
    async fn updates(
        &self,
        target: &Instance,
        installed: &[ModInfo],
    ) -> Result<Vec<ModInfo>, EngineError> {
        if installed.len() != self.hashes.len() {
            return Err(failure("expected one hash per installed mod"));
        }
        if !installed.is_empty() && matches!(target.loader, Loader::Unknown | Loader::Vanilla) {
            return Err(failure("a mod loader is required"));
        }
        let current = self.lookup().await?;
        let latest = self.latest(target).await?;
        let mut rows = installed.to_vec();
        for (row, hash) in rows.iter_mut().zip(&self.hashes) {
            let matched = current.get(hash);
            row.project_id = matched.map(|v| v.project_id.clone());
            row.installed_version_id = matched.map(|v| v.id.clone());
            row.status = match (matched, latest.get(hash)) {
                (None, _) => UpdateStatus::Unknown,
                (Some(_), None) => UpdateStatus::NoBuildForTarget {
                    alternatives: vec![],
                },
                (Some(old), Some(new)) if old.project_id != new.project_id => UpdateStatus::Unknown,
                (Some(old), Some(new)) if old.id == new.id => UpdateStatus::Current,
                (_, Some(new)) => new.available(),
            };
        }
        Ok(rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_secondary_file_is_never_offered_as_an_update() {
        let mut v:Version=serde_json::from_value(json!({"id":"v","project_id":"p","version_number":"1","files":[
            {"primary":false,"filename":"sources.jar","url":"https://example.invalid","hashes":{"sha512":"a".repeat(128)}}
        ]})).unwrap();
        assert_eq!(v.available(), UpdateStatus::Unknown);
        v.files[0].primary = true;
        v.files[0].hashes.sha512.clear();
        assert_eq!(v.available(), UpdateStatus::Unknown);
    }
}
