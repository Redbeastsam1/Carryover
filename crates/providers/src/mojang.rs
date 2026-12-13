//! Official Mojang version manifest v2 client, bounded disk cache, and verified DataVersion map.
use crate::modrinth::{validate_allowlisted_host, Http};
use carryover_types::{EngineError, McVersion, MinecraftVersionInfo, VersionKind};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, SystemTime},
};

pub const VERSION_MANIFEST_URL: &str =
    "https://piston-meta.mojang.com/mc/game/version_manifest_v2.json";
const CACHE_TTL: Duration = Duration::from_secs(24 * 60 * 60);
const AGENT: &str = concat!(
    "Carryover/",
    env!("CARGO_PKG_VERSION"),
    " (Minecraft desktop mod updater, ",
    env!("CARGO_PKG_REPOSITORY"),
    ")"
);

fn failure(error: impl std::fmt::Display) -> EngineError {
    EngineError::Failed(format!("Minecraft versions: {error}"))
}

#[derive(Debug, Clone, Copy)]
pub struct CuratedDataVersion {
    pub release: &'static str,
    pub data_version: i32,
    pub source: &'static str,
}

const MC_META_SOURCE: &str =
    "https://raw.githubusercontent.com/misode/mcmeta/summary/versions/data.json (Mojang version.json world_version; cross-checked with https://minecraft.wiki/w/Data_version)";

/// Curated Java Edition release -> NBT DataVersion table in chronological release order.
/// Every entry was verified in-session against official version.json world_version summaries.
/// Unverified releases remain `None` and emit `Warning::ReviewCompatibility`.
pub static CURATED_DATA_VERSIONS: &[CuratedDataVersion] = &[
    CuratedDataVersion {
        release: "1.14",
        data_version: 1952,
        source: MC_META_SOURCE,
    },
    CuratedDataVersion {
        release: "1.14.1",
        data_version: 1957,
        source: MC_META_SOURCE,
    },
    CuratedDataVersion {
        release: "1.14.2",
        data_version: 1963,
        source: MC_META_SOURCE,
    },
    CuratedDataVersion {
        release: "1.14.3",
        data_version: 1968,
        source: MC_META_SOURCE,
    },
    CuratedDataVersion {
        release: "1.14.4",
        data_version: 1976,
        source: MC_META_SOURCE,
    },
    CuratedDataVersion {
        release: "1.15",
        data_version: 2225,
        source: MC_META_SOURCE,
    },
    CuratedDataVersion {
        release: "1.15.1",
        data_version: 2227,
        source: MC_META_SOURCE,
    },
    CuratedDataVersion {
        release: "1.15.2",
        data_version: 2230,
        source: MC_META_SOURCE,
    },
    CuratedDataVersion {
        release: "1.16",
        data_version: 2566,
        source: MC_META_SOURCE,
    },
    CuratedDataVersion {
        release: "1.16.1",
        data_version: 2567,
        source: MC_META_SOURCE,
    },
    CuratedDataVersion {
        release: "1.16.2",
        data_version: 2578,
        source: MC_META_SOURCE,
    },
    CuratedDataVersion {
        release: "1.16.3",
        data_version: 2580,
        source: MC_META_SOURCE,
    },
    CuratedDataVersion {
        release: "1.16.4",
        data_version: 2584,
        source: MC_META_SOURCE,
    },
    CuratedDataVersion {
        release: "1.16.5",
        data_version: 2586,
        source: MC_META_SOURCE,
    },
    CuratedDataVersion {
        release: "1.17",
        data_version: 2724,
        source: MC_META_SOURCE,
    },
    CuratedDataVersion {
        release: "1.17.1",
        data_version: 2730,
        source: MC_META_SOURCE,
    },
    CuratedDataVersion {
        release: "1.18",
        data_version: 2860,
        source: MC_META_SOURCE,
    },
    CuratedDataVersion {
        release: "1.18.1",
        data_version: 2865,
        source: MC_META_SOURCE,
    },
    CuratedDataVersion {
        release: "1.18.2",
        data_version: 2975,
        source: MC_META_SOURCE,
    },
    CuratedDataVersion {
        release: "1.19",
        data_version: 3105,
        source: MC_META_SOURCE,
    },
    CuratedDataVersion {
        release: "1.19.1",
        data_version: 3117,
        source: MC_META_SOURCE,
    },
    CuratedDataVersion {
        release: "1.19.2",
        data_version: 3120,
        source: MC_META_SOURCE,
    },
    CuratedDataVersion {
        release: "1.19.3",
        data_version: 3218,
        source: MC_META_SOURCE,
    },
    CuratedDataVersion {
        release: "1.19.4",
        data_version: 3337,
        source: MC_META_SOURCE,
    },
    CuratedDataVersion {
        release: "1.20",
        data_version: 3463,
        source: MC_META_SOURCE,
    },
    CuratedDataVersion {
        release: "1.20.1",
        data_version: 3465,
        source: MC_META_SOURCE,
    },
    CuratedDataVersion {
        release: "1.20.2",
        data_version: 3578,
        source: MC_META_SOURCE,
    },
    CuratedDataVersion {
        release: "1.20.3",
        data_version: 3698,
        source: MC_META_SOURCE,
    },
    CuratedDataVersion {
        release: "1.20.4",
        data_version: 3700,
        source: MC_META_SOURCE,
    },
    CuratedDataVersion {
        release: "1.20.5",
        data_version: 3837,
        source: MC_META_SOURCE,
    },
    CuratedDataVersion {
        release: "1.20.6",
        data_version: 3839,
        source: MC_META_SOURCE,
    },
    CuratedDataVersion {
        release: "1.21",
        data_version: 3953,
        source: MC_META_SOURCE,
    },
    CuratedDataVersion {
        release: "1.21.1",
        data_version: 3955,
        source: MC_META_SOURCE,
    },
    CuratedDataVersion {
        release: "1.21.2",
        data_version: 4080,
        source: MC_META_SOURCE,
    },
    CuratedDataVersion {
        release: "1.21.3",
        data_version: 4082,
        source: MC_META_SOURCE,
    },
    CuratedDataVersion {
        release: "1.21.4",
        data_version: 4189,
        source: MC_META_SOURCE,
    },
    CuratedDataVersion {
        release: "1.21.5",
        data_version: 4325,
        source: MC_META_SOURCE,
    },
    CuratedDataVersion {
        release: "1.21.6",
        data_version: 4435,
        source: MC_META_SOURCE,
    },
    CuratedDataVersion {
        release: "1.21.7",
        data_version: 4438,
        source: MC_META_SOURCE,
    },
    CuratedDataVersion {
        release: "1.21.8",
        data_version: 4440,
        source: MC_META_SOURCE,
    },
    CuratedDataVersion {
        release: "1.21.9",
        data_version: 4554,
        source: MC_META_SOURCE,
    },
    CuratedDataVersion {
        release: "1.21.10",
        data_version: 4556,
        source: MC_META_SOURCE,
    },
    CuratedDataVersion {
        release: "1.21.11",
        data_version: 4671,
        source: MC_META_SOURCE,
    },
    CuratedDataVersion {
        release: "26.1",
        data_version: 4786,
        source: MC_META_SOURCE,
    },
    CuratedDataVersion {
        release: "26.1.1",
        data_version: 4788,
        source: MC_META_SOURCE,
    },
    CuratedDataVersion {
        release: "26.1.2",
        data_version: 4790,
        source: MC_META_SOURCE,
    },
    CuratedDataVersion {
        release: "26.2",
        data_version: 4903,
        source: MC_META_SOURCE,
    },
    CuratedDataVersion {
        release: "26.3",
        data_version: 5023,
        source: MC_META_SOURCE,
    },
    CuratedDataVersion {
        release: "26.4",
        data_version: 5136,
        source: MC_META_SOURCE,
    },
];

pub fn curated_data_version(release: &str) -> Option<i32> {
    CURATED_DATA_VERSIONS
        .iter()
        .find(|entry| entry.release == release)
        .map(|entry| entry.data_version)
}

#[derive(Debug, Deserialize)]
struct ManifestV2 {
    versions: Vec<ManifestEntry>,
}

#[derive(Debug, Deserialize)]
struct ManifestEntry {
    id: String,
    #[serde(rename = "type")]
    kind: String,
}

#[derive(Debug, Serialize, Deserialize)]
struct CachedManifest {
    fetched_at_unix_secs: u64,
    versions: Vec<CachedVersion>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CachedVersion {
    pub id: String,
    pub kind: VersionKind,
}

pub struct MojangClient<H> {
    http: Arc<H>,
    cache_path: Option<PathBuf>,
    ttl: Duration,
}

impl<H: Http> MojangClient<H> {
    pub fn new(http: Arc<H>) -> Self {
        let cache_path = directories::BaseDirs::new().map(|dirs| {
            dirs.cache_dir()
                .join("carryover/mojang_version_manifest_v2.json")
        });
        Self {
            http,
            cache_path,
            ttl: CACHE_TTL,
        }
    }

    pub fn with_cache_path(mut self, path: Option<PathBuf>) -> Self {
        self.cache_path = path;
        self
    }

    pub fn with_ttl(mut self, ttl: Duration) -> Self {
        self.ttl = ttl;
        self
    }

    /// Fetch official versions (`release` and `snapshot` only) with disk caching and expiry.
    /// When the cache is fresh, no network request is issued. When expired and offline,
    /// an existing readable cache is used before falling back to caller-supplied instance versions.
    pub async fn fetch_versions(&self) -> Result<Vec<CachedVersion>, EngineError> {
        let now = unix_now()?;
        let cached = self.read_cache();
        if let Some(ref cache) = cached {
            if now >= cache.fetched_at_unix_secs
                && now - cache.fetched_at_unix_secs < self.ttl.as_secs()
            {
                return Ok(cache.versions.clone());
            }
        }

        match self.fetch_remote().await {
            Ok(versions) => {
                if let Err(error) = self.write_cache(&CachedManifest {
                    fetched_at_unix_secs: now,
                    versions: versions.clone(),
                }) {
                    tracing::warn!(%error, "failed to write Mojang version manifest cache");
                }
                Ok(versions)
            }
            Err(error) => {
                if let Some(cache) = cached {
                    tracing::warn!(%error, "using stale Mojang version manifest cache offline");
                    return Ok(cache.versions);
                }
                Err(error)
            }
        }
    }

    async fn fetch_remote(&self) -> Result<Vec<CachedVersion>, EngineError> {
        validate_allowlisted_host(VERSION_MANIFEST_URL, &["piston-meta.mojang.com"])?;
        let response = tokio::time::timeout(
            Duration::from_secs(30),
            self.http.get_json(VERSION_MANIFEST_URL, AGENT),
        )
        .await
        .map_err(failure)??;
        if !(200..300).contains(&response.status) {
            return Err(failure(format!("HTTP {}", response.status)));
        }
        let manifest: ManifestV2 = serde_json::from_value(response.body).map_err(failure)?;
        let versions: Vec<_> = manifest
            .versions
            .into_iter()
            .filter_map(|entry| {
                let id = entry.id.trim().to_owned();
                if id.is_empty() {
                    return None;
                }
                let kind = match entry.kind.as_str() {
                    "release" => VersionKind::Release,
                    "snapshot" => VersionKind::Snapshot,
                    _ => return None,
                };
                Some(CachedVersion { id, kind })
            })
            .collect();
        if versions.is_empty() {
            return Err(failure(
                "manifest contained no release or snapshot versions",
            ));
        }
        Ok(versions)
    }

    fn read_cache(&self) -> Option<CachedManifest> {
        let path = self.cache_path.as_deref()?;
        let bytes = fs::read(path).ok()?;
        let cached: CachedManifest = serde_json::from_slice(&bytes).ok()?;
        (!cached.versions.is_empty()).then_some(cached)
    }

    fn write_cache(&self, cache: &CachedManifest) -> std::io::Result<()> {
        let Some(path) = self.cache_path.as_deref() else {
            return Ok(());
        };
        let parent = path
            .parent()
            .ok_or_else(|| std::io::Error::other("missing cache parent"))?;
        fs::create_dir_all(parent)?;
        let mut temp = tempfile::NamedTempFile::new_in(parent)?;
        serde_json::to_writer_pretty(temp.as_file_mut(), cache)?;
        temp.as_file_mut().flush()?;
        temp.as_file().sync_all()?;
        temp.persist(path).map_err(|e| e.error)?;
        Ok(())
    }
}

/// Merge manifest versions with verified world/curated `DataVersion`s.
pub fn resolve_versions(
    manifest: &[CachedVersion],
    world_data_versions: &HashMap<String, i32>,
) -> Vec<MinecraftVersionInfo> {
    manifest
        .iter()
        .map(|entry| MinecraftVersionInfo {
            version: McVersion {
                release: entry.id.clone(),
                data_version: lookup_data_version(&entry.id, world_data_versions),
            },
            kind: entry.kind,
        })
        .collect()
}

pub fn lookup_data_version(
    release: &str,
    world_data_versions: &HashMap<String, i32>,
) -> Option<i32> {
    let world = world_data_versions.get(release).copied();
    let curated = curated_data_version(release);
    match (world, curated) {
        (Some(w), Some(c)) if w != c => {
            tracing::warn!(
                release,
                world_data_version = w,
                curated_data_version = c,
                "world level.dat DataVersion disagrees with curated table; preferring world DataVersion"
            );
            Some(w)
        }
        (Some(w), _) => Some(w),
        (None, c) => c,
    }
}

fn unix_now() -> Result<u64, EngineError> {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .map_err(failure)
}

pub fn write_test_cache(path: &Path, fetched_at_unix_secs: u64, versions: &[(&str, VersionKind)]) {
    let cache = CachedManifest {
        fetched_at_unix_secs,
        versions: versions
            .iter()
            .map(|(id, kind)| CachedVersion {
                id: (*id).to_owned(),
                kind: *kind,
            })
            .collect(),
    };
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, serde_json::to_vec(&cache).unwrap()).unwrap();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modrinth::Response;
    use serde_json::json;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[derive(Default)]
    struct FakeHttp {
        calls: AtomicUsize,
        fail: bool,
        body: serde_json::Value,
    }

    impl Http for FakeHttp {
        async fn get_json(&self, url: &str, _agent: &str) -> Result<Response, EngineError> {
            assert_eq!(url, VERSION_MANIFEST_URL);
            self.calls.fetch_add(1, Ordering::SeqCst);
            if self.fail {
                return Err(EngineError::Failed("offline".into()));
            }
            Ok(Response {
                status: 200,
                remaining: None,
                reset_seconds: None,
                retry_after: None,
                body: self.body.clone(),
            })
        }

        async fn post(
            &self,
            _url: &str,
            _agent: &str,
            _body: &serde_json::Value,
        ) -> Result<Response, EngineError> {
            unreachable!()
        }
    }

    #[test]
    fn curated_data_versions_strictly_increase_with_release_order() {
        assert!(!CURATED_DATA_VERSIONS.is_empty());
        assert_eq!(curated_data_version("26.4"), Some(5136));
        assert_eq!(curated_data_version("unverified-future"), None);
        let mut seen = std::collections::HashSet::new();
        for entry in CURATED_DATA_VERSIONS {
            assert!(!entry.source.is_empty());
            assert!(seen.insert(entry.release), "duplicate {}", entry.release);
        }
        for pair in CURATED_DATA_VERSIONS.windows(2) {
            assert!(
                pair[0].data_version < pair[1].data_version,
                "expected {} ({}) < {} ({})",
                pair[0].release,
                pair[0].data_version,
                pair[1].release,
                pair[1].data_version
            );
            assert_eq!(
                cmp_release(pair[0].release, pair[1].release),
                std::cmp::Ordering::Less,
                "expected release {} < {}",
                pair[0].release,
                pair[1].release
            );
        }
    }

    fn cmp_release(a: &str, b: &str) -> std::cmp::Ordering {
        let parse = |s: &str| -> Vec<u32> { s.split('.').map(|p| p.parse().unwrap()).collect() };
        parse(a).cmp(&parse(b))
    }

    #[test]
    fn host_allowlist_enforces_https_and_exact_hosts() {
        assert!(
            validate_allowlisted_host(VERSION_MANIFEST_URL, &["piston-meta.mojang.com"]).is_ok()
        );
        assert!(validate_allowlisted_host(
            "http://piston-meta.mojang.com/x",
            &["piston-meta.mojang.com"]
        )
        .is_err());
        assert!(
            validate_allowlisted_host("https://evil.example/x", &["piston-meta.mojang.com"])
                .is_err()
        );
        assert!(validate_allowlisted_host(
            "https://piston-meta.mojang.com:8443/x",
            &["piston-meta.mojang.com"]
        )
        .is_err());
        assert!(validate_allowlisted_host(
            "https://user@piston-meta.mojang.com/x",
            &["piston-meta.mojang.com"]
        )
        .is_err());
        assert!(validate_allowlisted_host(
            "https://piston-meta.mojang.com/x#frag",
            &["piston-meta.mojang.com"]
        )
        .is_err());
    }

    #[tokio::test]
    async fn fetches_caches_respects_expiry_and_works_offline() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("cache/manifest.json");
        let http = Arc::new(FakeHttp {
            calls: AtomicUsize::new(0),
            fail: false,
            body: json!({
                "latest": { "release": "26.4", "snapshot": "26.4.1-rc-1" },
                "versions": [
                    { "id": "26.4.1-rc-1", "type": "snapshot" },
                    { "id": "26.4", "type": "release" },
                    { "id": "b1.7.3", "type": "old_beta" }
                ]
            }),
        });
        let client = MojangClient::new(http.clone())
            .with_cache_path(Some(cache.clone()))
            .with_ttl(Duration::from_secs(3600));
        let first = client.fetch_versions().await.unwrap();
        assert_eq!(first.len(), 2);
        assert_eq!(first[0].kind, VersionKind::Snapshot);
        assert_eq!(first[1].kind, VersionKind::Release);
        assert_eq!(http.calls.load(Ordering::SeqCst), 1);

        // Fresh cache serves offline without issuing HTTP requests.
        let offline = Arc::new(FakeHttp {
            calls: AtomicUsize::new(0),
            fail: true,
            body: json!({}),
        });
        let offline_client = MojangClient::new(offline.clone())
            .with_cache_path(Some(cache.clone()))
            .with_ttl(Duration::from_secs(3600));
        let cached = offline_client.fetch_versions().await.unwrap();
        assert_eq!(cached.len(), 2);
        assert_eq!(offline.calls.load(Ordering::SeqCst), 0);

        // Expired cache triggers a remote refresh.
        write_test_cache(&cache, 1, &[("1.21.4", VersionKind::Release)]);
        let refreshed = client.fetch_versions().await.unwrap();
        assert_eq!(refreshed[1].id, "26.4");
        assert_eq!(http.calls.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn world_data_version_overrides_disagreeing_curated_entry() {
        let mut worlds = HashMap::new();
        worlds.insert("26.4".to_owned(), 5999);
        assert_eq!(lookup_data_version("26.4", &worlds), Some(5999));

        let resolved = resolve_versions(
            &[
                CachedVersion {
                    id: "26.4".into(),
                    kind: VersionKind::Release,
                },
                CachedVersion {
                    id: "1.21.4".into(),
                    kind: VersionKind::Release,
                },
            ],
            &worlds,
        );
        assert_eq!(resolved[0].version.data_version, Some(5999));
        assert_eq!(resolved[1].version.data_version, Some(4189));
    }
}
