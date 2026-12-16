use cap_fs_ext::{DirExt, FollowSymlinks, OpenOptionsFollowExt};
use cap_std::{
    ambient_authority,
    fs::{Dir, OpenOptions},
};
use carryover_types::*;
use sha2::{Digest, Sha512};
use std::{
    io::{self, Read},
    path::PathBuf,
};

const MAX_ARCHIVES: usize = 2000;

pub(super) struct Archives {
    pub searchable: Vec<ModInfo>,
    pub hashes: Vec<String>,
    pub other: Vec<ModInfo>,
}

fn hash(dir: &Dir, name: &std::ffi::OsStr) -> io::Result<String> {
    let meta = dir.symlink_metadata(name)?;
    if !meta.is_file() || meta.len() > providers::MAX_JAR_BYTES {
        return Err(io::Error::other(
            "pack is not a regular archive within the size limit",
        ));
    }
    let mut options = OpenOptions::new();
    options.read(true).follow(FollowSymlinks::No);
    let mut file = dir
        .open_with(name, &options)?
        .take(providers::MAX_JAR_BYTES + 1);
    let mut digest = Sha512::new();
    let mut buf = [0; 32 * 1024];
    let mut total = 0u64;
    loop {
        let size = file.read(&mut buf)?;
        if size == 0 {
            break;
        }
        total += size as u64;
        if total > providers::MAX_JAR_BYTES {
            return Err(io::Error::other("pack exceeds size limit"));
        }
        digest.update(&buf[..size]);
    }
    Ok(format!("{:x}", digest.finalize()))
}

pub(super) fn scan(root: PathBuf, kind: UpdateKind) -> io::Result<Archives> {
    let folder = match kind {
        UpdateKind::ResourcePack => "resourcepacks",
        UpdateKind::ShaderPack => "shaderpacks",
        UpdateKind::Mod => return Err(io::Error::other("expected pack kind")),
    };
    if !root.is_absolute() || !root.symlink_metadata()?.is_dir() {
        return Err(io::Error::other("expected a registered game directory"));
    }
    let game = Dir::open_ambient_dir(root, ambient_authority())?;
    let mut out = Archives {
        searchable: vec![],
        hashes: vec![],
        other: vec![],
    };
    let packs = match game.open_dir_nofollow(folder) {
        Ok(packs) => packs,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(out),
        Err(e) => return Err(e),
    };
    let mut entries = Vec::new();
    for entry in packs.entries()?.take(MAX_ARCHIVES + 1) {
        entries.push(entry?.file_name());
    }
    if entries.len() > MAX_ARCHIVES {
        return Err(io::Error::other("too many pack entries"));
    }
    entries.sort();
    for name in entries {
        let Some(file_name) = name.to_str() else {
            return Err(io::Error::other("pack filename is not valid UTF-8"));
        };
        if !std::path::Path::new(&name)
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("zip"))
        {
            continue;
        }
        let mut row = ModInfo {
            file_name: file_name.into(),
            id: file_name.into(),
            name: file_name.into(),
            installed: "unknown".into(),
            installed_version_id: None,
            project_id: None,
            status: UpdateStatus::Unknown,
        };
        match hash(&packs, &name) {
            Ok(hash) => {
                out.searchable.push(row);
                out.hashes.push(hash);
            }
            Err(e) => {
                row.status = UpdateStatus::Unreadable {
                    reason: e.to_string(),
                };
                out.other.push(row);
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Engine, RealEngine};
    use providers::{Http, Response};
    use serde_json::{json, Value};
    use std::fs;

    struct Server {
        kind: UpdateKind,
        hash: String,
    }
    impl Server {
        fn response(body: Value) -> Result<Response, EngineError> {
            Ok(Response {
                status: 200,
                remaining: None,
                reset_seconds: None,
                retry_after: None,
                body,
            })
        }
    }
    impl Http for Server {
        async fn post(&self, url: &str, _: &str, body: &Value) -> Result<Response, EngineError> {
            assert_eq!(body["hashes"], json!([self.hash]));
            let id = if url.ends_with("/update") {
                assert_eq!(body["version_types"], json!(["release"]));
                assert_eq!(body["game_versions"], json!(["1.21"]));
                match self.kind {
                    UpdateKind::ResourcePack => assert_eq!(body["loaders"], json!(["minecraft"])),
                    UpdateKind::ShaderPack => {
                        assert!(body["loaders"].as_array().unwrap().contains(&json!("iris")))
                    }
                    UpdateKind::Mod => panic!("unexpected mod request"),
                }
                "new"
            } else {
                "old"
            };
            Self::response(json!({(&self.hash): {
                "id": id, "project_id": "pack", "version_number": id,
                "files": [{"primary": true, "filename": "new.zip",
                    "url": "https://cdn.modrinth.com/new.zip", "hashes": {"sha512": "a".repeat(128)}}],
            }}))
        }
        async fn get_json(&self, url: &str, _: &str) -> Result<Response, EngineError> {
            assert!(url.starts_with("https://api.modrinth.com/v2/projects?ids="));
            Self::response(
                json!([{ "id": "pack", "project_type": if self.kind == UpdateKind::ShaderPack { "shader" } else { "resourcepack" } }]),
            )
        }
    }

    #[tokio::test]
    async fn checks_pack_metadata_without_writing_or_requesting_download() {
        for (kind, folder) in [
            (UpdateKind::ResourcePack, "resourcepacks"),
            (UpdateKind::ShaderPack, "shaderpacks"),
        ] {
            let temp = tempfile::tempdir().unwrap();
            let root = temp.path().join(folder);
            fs::create_dir(&root).unwrap();
            let file = root.join("old.zip");
            let archive = b"test fixture archive bytes";
            fs::write(&file, archive).unwrap();
            let engine = RealEngine::with_http(
                vec![Instance {
                    id: "game".into(),
                    name: "game".into(),
                    root: temp.path().to_owned(),
                    launcher: Launcher::Folder,
                    loader: Loader::Unknown,
                    version: McVersion {
                        release: "1.21".into(),
                        data_version: None,
                    },
                }],
                Server {
                    kind,
                    hash: format!("{:x}", Sha512::digest(archive)),
                },
            );
            let mut stream = engine.submit(EngineCommand::CheckModUpdates {
                instance: "game".into(),
                target_version: McVersion {
                    release: "1.21".into(),
                    data_version: None,
                },
                release_channel: ReleaseChannel::default(),
                kind,
            });
            let Some(Event::Updates(result)) = stream.recv().await else {
                panic!("missing pack update result")
            };
            assert_eq!(result.kind, kind);
            assert_eq!(result.entries[0].file_name, "old.zip");
            assert_eq!(
                result.entries[0].installed_version_id.as_deref(),
                Some("old")
            );
            assert!(
                matches!(&result.entries[0].status, UpdateStatus::Available {version_id,..} if version_id == "new")
            );
            assert_eq!(stream.recv().await, Some(Event::Completed));
            assert_eq!(fs::read(file).unwrap(), archive);
            assert_eq!(fs::read_dir(root).unwrap().count(), 1);
        }
    }
}
