//! Modrinth v2. Only archive hashes and compatibility filters leave the client.
use super::{Modrinth, Provider};
use carryover_types::{
    EngineError, Instance, Loader, ModInfo, ReleaseChannel, UpdateKind, UpdateStatus,
};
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
    fn get(
        &self,
        _url: &str,
        _agent: &str,
    ) -> impl Future<Output = Result<DownloadResponse, EngineError>> + Send {
        std::future::ready(Err(failure("downloads unsupported")))
    }
    fn get_json(
        &self,
        _url: &str,
        _agent: &str,
    ) -> impl Future<Output = Result<Response, EngineError>> + Send {
        std::future::ready(Err(failure("JSON GET unsupported")))
    }
    fn post(
        &self,
        url: &str,
        user_agent: &str,
        body: &Value,
    ) -> impl Future<Output = Result<Response, EngineError>> + Send;
}

#[derive(Clone)]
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
    async fn get(&self, url: &str, agent: &str) -> Result<DownloadResponse, EngineError> {
        validate_url(url)?;
        let r = self
            .0
            .get(url)
            .timeout(download_budget(MAX_JAR_BYTES))
            .header(reqwest::header::USER_AGENT, agent)
            .send()
            .await
            .map_err(failure)?;
        let number = |key: &str| r.headers().get(key)?.to_str().ok()?.parse().ok();
        Ok(DownloadResponse {
            status: r.status().as_u16(),
            length: r.content_length(),
            remaining: number("x-ratelimit-remaining"),
            reset_seconds: number("x-ratelimit-reset"),
            retry_after: number("retry-after"),
            body: DownloadBody::Network(r),
        })
    }

    async fn get_json(&self, url: &str, agent: &str) -> Result<Response, EngineError> {
        const MAX_JSON_BYTES: usize = 16 * 1024 * 1024;
        validate_allowlisted_host(url, &["piston-meta.mojang.com", "api.modrinth.com"])?;
        let mut r = self
            .0
            .get(url)
            .timeout(Duration::from_secs(30))
            .header(reqwest::header::USER_AGENT, agent)
            .send()
            .await
            .map_err(failure)?;
        let number = |key: &str| r.headers().get(key)?.to_str().ok()?.parse().ok();
        let status = r.status().as_u16();
        let remaining = number("x-ratelimit-remaining");
        let reset_seconds = number("x-ratelimit-reset");
        let retry_after = number("retry-after");
        if r.content_length()
            .is_some_and(|n| n > MAX_JSON_BYTES as u64)
        {
            return Err(failure("metadata response too large"));
        }
        let body = if r.status().is_success() {
            let mut bytes = Vec::new();
            while let Some(chunk) = r.chunk().await.map_err(failure)? {
                if bytes.len().saturating_add(chunk.len()) > MAX_JSON_BYTES {
                    return Err(failure("metadata response too large"));
                }
                bytes.extend_from_slice(&chunk);
            }
            serde_json::from_slice(&bytes).map_err(failure)?
        } else {
            Value::Null
        };
        Ok(Response {
            status,
            remaining,
            reset_seconds,
            retry_after,
            body,
        })
    }

    async fn post(
        &self,
        url: &str,
        user_agent: &str,
        body: &Value,
    ) -> Result<Response, EngineError> {
        validate_allowlisted_host(url, &["api.modrinth.com"])?;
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
pub struct Dependency {
    pub dependency_type: String,
    pub project_id: Option<String>,
    pub version_id: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct Version {
    #[serde(default)]
    pub dependencies: Vec<Dependency>,
    pub id: String,
    pub project_id: String,
    pub version_number: String,
    #[serde(default)]
    version_type: ReleaseChannel,
    #[serde(default)]
    pub files: Vec<VersionFile>,
}

#[derive(Debug, Deserialize)]
pub struct VersionFile {
    #[serde(default)]
    pub size: u64,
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
    release_channel: ReleaseChannel,
}

impl<H: Http> ModrinthClient<H> {
    pub fn new(http: H) -> Self {
        Self {
            http: Arc::new(http),
            next: Arc::new(Mutex::new(Instant::now())),
            hashes: vec![],
            release_channel: ReleaseChannel::Release,
        }
    }

    pub fn http(&self) -> &Arc<H> {
        &self.http
    }

    /// Bind one SHA-512 per installed row in scanner order. Duplicate hashes
    /// (multi-mod archives) share a lookup. All bindings share the rate gate.
    pub fn with_hashes(&self, hashes: Vec<String>) -> Self {
        Self {
            http: self.http.clone(),
            next: self.next.clone(),
            hashes,
            release_channel: self.release_channel,
        }
    }

    pub fn with_release_channel(mut self, channel: ReleaseChannel) -> Self {
        self.release_channel = channel;
        self
    }

    fn allowed_channels(&self) -> &[ReleaseChannel] {
        use ReleaseChannel::*;
        match self.release_channel {
            Release => &[Release],
            Beta => &[Release, Beta],
            Alpha => &[Release, Beta, Alpha],
        }
    }

    async fn request<T: serde::de::DeserializeOwned>(
        &self,
        url: &str,
        body: Option<Value>,
    ) -> Result<T, EngineError> {
        // Serialize requests so concurrent checks observe the last response's budget.
        let mut next = self.next.lock().await;
        for attempt in 0..=3 {
            sleep_until(*next).await;
            let response = if let Some(body) = &body {
                self.http.post(url, AGENT, body).await?
            } else {
                self.http.get_json(url, AGENT).await?
            };
            let limited = rate(
                &mut next,
                response.status,
                response.remaining,
                response.reset_seconds,
                response.retry_after,
                attempt,
            )?;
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
        self.batches(Some((target, UpdateKind::Mod))).await
    }

    async fn batches(
        &self,
        target: Option<(&Instance, UpdateKind)>,
    ) -> Result<Versions, EngineError> {
        let mut hashes: Vec<_> = self.hashes.iter().collect();
        hashes.sort_unstable();
        hashes.dedup();
        if hashes.iter().any(|h| !valid_hash(h)) {
            return Err(failure("invalid SHA-512"));
        }
        let mut versions = Versions::new();
        for batch in hashes.chunks(BATCH) {
            let mut body = json!({"algorithm":"sha512","hashes":batch});
            let url = if let Some((instance, kind)) = target {
                body["loaders"] = match kind {
                    UpdateKind::ResourcePack => json!(["minecraft"]),
                    UpdateKind::ShaderPack => {
                        json!(["iris", "optifine", "vanilla-shader", "canvas"])
                    }
                    UpdateKind::Mod => {
                        let loader = match instance.loader {
                            Loader::Fabric => "fabric",
                            Loader::Quilt => "quilt",
                            Loader::Forge => "forge",
                            Loader::NeoForge => "neoforge",
                            Loader::Unknown | Loader::Vanilla => {
                                return Err(failure("a mod loader is required"))
                            }
                        };
                        json!([loader])
                    }
                };
                body["game_versions"] = json!([instance.version.release]);
                body["version_types"] = json!(self.allowed_channels());
                UPDATE
            } else {
                LOOKUP
            };
            let mut response: Versions = self.request(url, Some(body)).await?;
            if target.is_some() {
                response
                    .retain(|_, version| self.allowed_channels().contains(&version.version_type));
            }
            versions.extend(response);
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
        Ok(self.updates_with_versions(target, installed).await?.0)
    }
}

impl<H: Http> ModrinthClient<H> {
    pub async fn updates_with_versions(
        &self,
        target: &Instance,
        installed: &[ModInfo],
    ) -> Result<(Vec<ModInfo>, Versions), EngineError> {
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
        Ok((rows, latest))
    }
}

#[derive(Deserialize)]
struct ProjectKind {
    id: String,
    project_type: String,
}

impl<H: Http> ModrinthClient<H> {
    pub async fn pack_updates(
        &self,
        target: &Instance,
        installed: &[ModInfo],
        kind: UpdateKind,
    ) -> Result<Vec<ModInfo>, EngineError> {
        let expected = match kind {
            UpdateKind::ResourcePack => "resourcepack",
            UpdateKind::ShaderPack => "shader",
            UpdateKind::Mod => return Err(failure("expected pack kind")),
        };
        if installed.len() != self.hashes.len() {
            return Err(failure("expected one hash per installed pack"));
        }
        let current = self.lookup().await?;
        let mut ids: Vec<_> = current.values().map(|v| &v.project_id).collect();
        ids.sort_unstable();
        ids.dedup();
        let mut matching = std::collections::HashSet::new();
        for batch in ids.chunks(BATCH) {
            let mut url =
                reqwest::Url::parse("https://api.modrinth.com/v2/projects").map_err(failure)?;
            let ids = serde_json::to_string(batch).map_err(failure)?;
            url.query_pairs_mut().append_pair("ids", &ids);
            let projects: Vec<ProjectKind> = self.request(url.as_str(), None).await?;
            matching.extend(
                projects
                    .into_iter()
                    .filter(|p| p.project_type == expected)
                    .map(|p| p.id),
            );
        }
        let known = |hash: &String| {
            current
                .get(hash)
                .filter(|v| matching.contains(&v.project_id))
        };
        let hashes = self
            .hashes
            .iter()
            .filter(|hash| known(hash).is_some())
            .cloned()
            .collect();
        let latest = self
            .with_hashes(hashes)
            .batches(Some((target, kind)))
            .await?;
        let mut rows = installed.to_vec();
        for (row, hash) in rows.iter_mut().zip(&self.hashes) {
            let Some(old) = known(hash) else { continue };
            row.installed.clone_from(&old.version_number);
            row.project_id = Some(old.project_id.clone());
            row.installed_version_id = Some(old.id.clone());
            row.status = match latest.get(hash) {
                None => UpdateStatus::NoBuildForTarget {
                    alternatives: vec![],
                },
                Some(new) if new.project_id != old.project_id => UpdateStatus::Unknown,
                Some(new) if new.id == old.id => UpdateStatus::Current,
                Some(new) => {
                    let status = new.available();
                    match &status {
                        UpdateStatus::Available { file_name, url, .. }
                            if std::path::Path::new(file_name)
                                .extension()
                                .is_some_and(|ext| ext.eq_ignore_ascii_case("zip"))
                                && validate_url(url).is_ok() =>
                        {
                            status
                        }
                        _ => UpdateStatus::Unknown,
                    }
                }
            };
        }
        Ok(rows)
    }
}

fn download_budget(bytes: u64) -> Duration {
    let bytes = if bytes == 0 { MAX_JAR_BYTES } else { bytes };
    Duration::from_secs(60 + bytes.div_ceil(1024 * 1024))
}
pub const MAX_JAR_BYTES: u64 = 256 * 1024 * 1024;
pub enum DownloadBody {
    Network(reqwest::Response),
    Chunks(Vec<Result<Vec<u8>, EngineError>>),
}
pub struct DownloadResponse {
    pub status: u16,
    pub length: Option<u64>,
    pub remaining: Option<u64>,
    pub reset_seconds: Option<u64>,
    pub retry_after: Option<u64>,
    pub body: DownloadBody,
}

pub fn validate_allowlisted_host(url: &str, hosts: &[&str]) -> Result<(), EngineError> {
    let u = reqwest::Url::parse(url).map_err(failure)?;
    let Some(host) = u.host_str() else {
        return Err(failure("untrusted URL"));
    };
    if u.scheme() != "https"
        || !hosts.contains(&host)
        || u.port().is_some()
        || !u.username().is_empty()
        || u.password().is_some()
        || u.fragment().is_some()
    {
        return Err(failure("untrusted URL"));
    }
    Ok(())
}

pub fn validate_url(url: &str) -> Result<(), EngineError> {
    validate_allowlisted_host(url, &["cdn.modrinth.com"])
        .map_err(|_| failure("untrusted download URL"))
}

fn rate(
    next: &mut Instant,
    status: u16,
    remaining: Option<u64>,
    reset: Option<u64>,
    retry: Option<u64>,
    attempt: u32,
) -> Result<bool, EngineError> {
    let limited = status == 429;
    if limited || remaining == Some(0) {
        let wait = retry
            .into_iter()
            .chain(reset)
            .max()
            .unwrap_or(if limited { 1 << attempt } else { 60 })
            .max(1);
        *next = Instant::now()
            .checked_add(Duration::from_secs(wait))
            .ok_or_else(|| failure("invalid rate limit"))?;
    }
    Ok(limited)
}

impl<H: Http> ModrinthClient<H> {
    pub async fn download_sized(
        &self,
        url: &str,
        size: u64,
        tx: tokio::sync::mpsc::Sender<Vec<u8>>,
    ) -> Result<(), EngineError> {
        if size > MAX_JAR_BYTES {
            return Err(failure("download too large"));
        }
        tokio::time::timeout(download_budget(size), self.download(url, tx))
            .await
            .map_err(failure)?
    }
    /// Production HTTP disables redirects. Never feed a redirect body to the writer.
    pub async fn download(
        &self,
        url: &str,
        chunks_tx: tokio::sync::mpsc::Sender<Vec<u8>>,
    ) -> Result<(), EngineError> {
        validate_url(url)?;
        let mut next = self.next.lock().await;
        for attempt in 0..=3 {
            sleep_until(*next).await;
            let response =
                tokio::time::timeout(download_budget(MAX_JAR_BYTES), self.http.get(url, AGENT))
                    .await
                    .map_err(failure)??;
            if rate(
                &mut next,
                response.status,
                response.remaining,
                response.reset_seconds,
                response.retry_after,
                attempt,
            )? {
                continue;
            }
            if response.status != 200 || response.length.is_some_and(|n| n > MAX_JAR_BYTES) {
                return Err(failure("invalid download status or size"));
            }
            drop(next);
            let mut received = 0u64;
            let mut accept = |bytes: &[u8]| {
                received = received.saturating_add(bytes.len() as u64);
                if received > MAX_JAR_BYTES {
                    return Err(failure("download too large"));
                }
                Ok(())
            };
            tokio::time::timeout(download_budget(MAX_JAR_BYTES), async {
                match response.body {
                    DownloadBody::Network(mut r) => {
                        while let Some(bytes) = r.chunk().await.map_err(failure)? {
                            accept(&bytes)?;
                            chunks_tx.send(bytes.to_vec()).await.map_err(failure)?;
                        }
                    }
                    DownloadBody::Chunks(chunks) => {
                        for chunk in chunks {
                            let chunk = chunk?;
                            accept(&chunk)?;
                            chunks_tx.send(chunk).await.map_err(failure)?;
                        }
                    }
                }
                Ok::<_, EngineError>(())
            })
            .await
            .map_err(failure)??;
            if received == 0 || response.length.is_some_and(|n| n != received) {
                return Err(failure("truncated download"));
            }
            return Ok(());
        }
        Err(failure("rate limited after four attempts"))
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
