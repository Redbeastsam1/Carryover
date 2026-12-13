use flate2::{write::GzEncoder, Compression};
use providers::{Http, Response};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, HashMap},
    fs::{self, File},
    io::Write,
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};
use zip::{write::SimpleFileOptions, ZipWriter};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TreeEntry {
    Dir,
    File { bytes: Vec<u8> },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CanaryEntry {
    pub is_dir: bool,
    pub bytes: Option<Vec<u8>>,
    pub mtime_nanos: u128,
}

/// Captures exact recursive directory layout (including empty dirs) and file hashes.
pub fn snapshot_tree(root: &Path) -> BTreeMap<PathBuf, TreeEntry> {
    let mut out = BTreeMap::new();
    if !root.exists() {
        return out;
    }
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for item in fs::read_dir(&dir).unwrap() {
            let entry = item.unwrap();
            let path = entry.path();
            let rel = path.strip_prefix(root).unwrap().to_path_buf();
            let ty = entry.file_type().unwrap();
            if ty.is_dir() {
                out.insert(rel, TreeEntry::Dir);
                stack.push(path);
            } else if ty.is_file() {
                out.insert(
                    rel,
                    TreeEntry::File {
                        bytes: fs::read(&path).unwrap(),
                    },
                );
            }
        }
    }
    out
}

/// Captures hashes and modified timestamps for source and canary mutation detection.
pub fn snapshot_canary(root: &Path) -> BTreeMap<PathBuf, CanaryEntry> {
    let mut out = BTreeMap::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for item in fs::read_dir(&dir).unwrap() {
            let entry = item.unwrap();
            let path = entry.path();
            let rel = path.strip_prefix(root).unwrap().to_path_buf();
            let meta = fs::symlink_metadata(&path).unwrap();
            let mtime_nanos = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_nanos());
            if meta.is_dir() {
                out.insert(
                    rel,
                    CanaryEntry {
                        is_dir: true,
                        bytes: None,
                        mtime_nanos,
                    },
                );
                stack.push(path);
            } else {
                out.insert(
                    rel,
                    CanaryEntry {
                        is_dir: false,
                        bytes: Some(fs::read(&path).unwrap()),
                        mtime_nanos,
                    },
                );
            }
        }
    }
    out
}

fn write_file(path: &Path, bytes: &[u8]) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, bytes).unwrap();
}

pub fn gzip_nbt_level(release: &str, data_version: i32) -> Vec<u8> {
    fn put_str(buf: &mut Vec<u8>, s: &str) {
        buf.extend_from_slice(&(s.len() as u16).to_be_bytes());
        buf.extend_from_slice(s.as_bytes());
    }
    let mut raw = Vec::new();
    raw.push(10);
    put_str(&mut raw, "");
    raw.push(10);
    put_str(&mut raw, "Data");
    raw.push(3);
    put_str(&mut raw, "DataVersion");
    raw.extend_from_slice(&data_version.to_be_bytes());
    raw.push(10);
    put_str(&mut raw, "Version");
    raw.push(8);
    put_str(&mut raw, "Name");
    put_str(&mut raw, release);
    raw.push(0);
    raw.push(0);
    raw.push(0);

    let mut enc = GzEncoder::new(Vec::new(), Compression::default());
    enc.write_all(&raw).unwrap();
    enc.finish().unwrap()
}

pub fn gzip_nbt_schematic(data_version: i32) -> Vec<u8> {
    fn put_str(buf: &mut Vec<u8>, s: &str) {
        buf.extend_from_slice(&(s.len() as u16).to_be_bytes());
        buf.extend_from_slice(s.as_bytes());
    }
    let mut raw = Vec::new();
    raw.push(10);
    put_str(&mut raw, "");
    raw.push(3);
    put_str(&mut raw, "MinecraftDataVersion");
    raw.extend_from_slice(&data_version.to_be_bytes());
    raw.push(0);

    let mut enc = GzEncoder::new(Vec::new(), Compression::default());
    enc.write_all(&raw).unwrap();
    enc.finish().unwrap()
}

pub fn build_synthetic_jar(path: &Path, fabric_mod_json: &[u8]) -> String {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    let file = File::create(path).unwrap();
    let mut zip = ZipWriter::new(file);
    zip.start_file("fabric.mod.json", SimpleFileOptions::default())
        .unwrap();
    zip.write_all(fabric_mod_json).unwrap();
    zip.start_file("assets/icon.png", SimpleFileOptions::default())
        .unwrap();
    zip.write_all(b"\x89PNG\r\n\x1a\nsynthetic").unwrap();
    zip.finish().unwrap();
    scanner::read_jar(path).unwrap().sha512
}

pub fn build_zip_pack(path: &Path, description: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    let mut zip = ZipWriter::new(File::create(path).unwrap());
    zip.start_file("pack.mcmeta", SimpleFileOptions::default())
        .unwrap();
    zip.write_all(
        format!(r#"{{"pack":{{"pack_format":46,"description":"{description}"}}}}"#).as_bytes(),
    )
    .unwrap();
    zip.finish().unwrap();
}

/// Offline Modrinth stub that reports every known mod hash as already current
/// (`Current`) so non-updated mods copy deterministically in `Plan`/`Execute`.
pub struct CurrentModrinthHttp {
    pub hashes: HashMap<String, (String, String)>,
}

impl Http for CurrentModrinthHttp {
    async fn post(
        &self,
        _url: &str,
        _agent: &str,
        body: &Value,
    ) -> Result<Response, carryover_types::EngineError> {
        let mut map = serde_json::Map::new();
        if let Some(req_hashes) = body["hashes"].as_array() {
            for h in req_hashes.iter().filter_map(Value::as_str) {
                if let Some((project_id, version_id)) = self.hashes.get(h) {
                    map.insert(
                        h.to_string(),
                        json!({
                            "id": version_id,
                            "project_id": project_id,
                            "version_number": "1.0.0",
                            "files": [],
                        }),
                    );
                }
            }
        }
        Ok(Response {
            status: 200,
            remaining: None,
            reset_seconds: None,
            retry_after: None,
            body: Value::Object(map),
        })
    }
}

pub struct RealisticPrismFixture {
    pub instance_dir: PathBuf,
    pub game_root: PathBuf,
    pub mod_hashes: HashMap<String, (String, String)>,
}

impl RealisticPrismFixture {
    pub fn populate(instance_dir: &Path, include_corrupt_mod: bool) -> Self {
        let game_root = instance_dir.join(".minecraft");
        fs::create_dir_all(&game_root).unwrap();

        // Prism launcher metadata outside `.minecraft`.
        write_file(
            &instance_dir.join("instance.cfg"),
            b"InstanceType=OneSix\nname=Realistic Source 1.21.4\n",
        );
        write_file(
            &instance_dir.join("mmc-pack.json"),
            br#"{"formatVersion":1,"components":[{"uid":"net.minecraft","version":"1.21.4"},{"uid":"net.fabricmc.fabric-loader","version":"0.16.10"}]}"#,
        );

        // Saves: multiple worlds with gzip NBT level.dat, nested region files, session.lock, empty dirs, Unicode & spaces.
        write_file(
            &game_root.join("saves/Survival (Overworld)/level.dat"),
            &gzip_nbt_level("1.21.4", 4189),
        );
        write_file(
            &game_root.join("saves/Survival (Overworld)/region/r.0.0.mca"),
            b"region-payload-0-0",
        );
        write_file(
            &game_root.join("saves/Survival (Overworld)/session.lock"),
            b"busy-lock",
        );
        fs::create_dir_all(game_root.join("saves/Survival (Overworld)/datapacks")).unwrap();

        write_file(
            &game_root.join("saves/Caf\u{00e9} World \u{1f30d}/level.dat"),
            &gzip_nbt_level("1.21.4", 4189),
        );
        write_file(
            &game_root.join("saves/Caf\u{00e9} World \u{1f30d}/region/regi\u{00f3}n \u{2116}1.mca"),
            b"unicode-region-data",
        );
        fs::create_dir_all(game_root.join("saves/Creative Test/playerdata")).unwrap();
        write_file(
            &game_root.join("saves/Creative Test/level.dat"),
            &gzip_nbt_level("1.21.4", 4189),
        );

        // Mods: valid jar, jar with raw literal newline inside fabric.mod.json string, optional corrupt jar.
        let mut mod_hashes = HashMap::new();
        let sodium_hash = build_synthetic_jar(
            &game_root.join("mods/sodium-fabric-0.6.0.jar"),
            br#"{"schemaVersion":1,"id":"sodium","version":"0.6.0","name":"Sodium"}"#,
        );
        mod_hashes.insert(sodium_hash, ("A0W8k0aa".into(), "ver-sodium".into()));

        let newline_hash = build_synthetic_jar(
            &game_root.join("mods/newline-desc-1.2.jar"),
            b"{\"schemaVersion\":1,\"id\":\"newlinemod\",\"version\":\"1.2.0\",\"name\":\"Newline Mod\",\"description\":\"line1\nline2\"}",
        );
        mod_hashes.insert(newline_hash, ("B0W8k0bb".into(), "ver-newline".into()));

        if include_corrupt_mod {
            write_file(
                &game_root.join("mods/corrupt-broken.jar"),
                b"not-a-valid-zip-header",
            );
        }

        // Configs: matched mod configs + unmatched configs + iris shader config.
        write_file(
            &game_root.join("config/sodium-options.json"),
            br#"{"quality":{"weather_quality":"FANCY"}}"#,
        );
        write_file(
            &game_root.join("config/sodium/extra.toml"),
            b"cloud_height = 192\n",
        );
        write_file(
            &game_root.join("config/newlinemod.toml"),
            b"enabled = true\n",
        );
        write_file(
            &game_root.join("config/custom_misc.toml"),
            b"enabled = true\n",
        );
        write_file(
            &game_root.join("config/foo/bar.cfg"),
            b"nested_setting=42\n",
        );

        // Resourcepacks (zip + folder), Shaderpacks, Screenshots, servers.dat, options.txt.
        build_zip_pack(&game_root.join("resourcepacks/VanillaTweaks.zip"), "Tweaks");
        write_file(
            &game_root.join("resourcepacks/Custom Folder Pack/pack.mcmeta"),
            br#"{"pack":{"pack_format":46,"description":"Folder Pack"}}"#,
        );
        write_file(
            &game_root.join("resourcepacks/Custom Folder Pack/assets/readme.txt"),
            b"custom assets",
        );
        fs::create_dir_all(game_root.join("resourcepacks/Custom Folder Pack/empty_sub")).unwrap();

        build_zip_pack(
            &game_root.join("shaderpacks/ComplementaryReimagined.zip"),
            "Shaders",
        );
        write_file(
            &game_root.join("screenshots/2026-04-01_12.00.00 (Base).png"),
            b"\x89PNG\r\n\x1a\nscreenshot-pixels",
        );
        write_file(
            &game_root.join("servers.dat"),
            b"\x0a\x00\x00servers-payload",
        );
        write_file(&game_root.join("options.txt"), b"lang:en_us\nfov:90\n");

        // Phase 2 layouts: Xaero (modern & legacy), Litematica, Schematics.
        write_file(
            &game_root.join("xaero/minimap/Multiplayer_play.example.com_25565/dim%0/waypoints.txt"),
            b"waypoint:Spawn:S:0:70:0:1:false:0\n",
        );
        write_file(
            &game_root
                .join("xaero/world-map/Multiplayer_play.example.com_25565/mw$default_1/region.mca"),
            b"xaero-map-tile",
        );
        write_file(
            &game_root.join(
                "XaeroWaypoints/Multiplayer_legacy.example.org/dim%0/mw$default_1/waypoints.txt",
            ),
            b"legacy-waypoint\n",
        );
        write_file(
            &game_root.join("config/litematica/litematica_play_example_com.json"),
            br#"{"renderers":{"enableRendering":true}}"#,
        );
        write_file(
            &game_root.join("config/litematica.json"),
            br#"{"generic":{"easyPlaceMode":true}}"#,
        );
        write_file(
            &game_root.join("config/malilib.json"),
            br#"{"Generic":{"openGuiConfigs":"M,C"}}"#,
        );
        write_file(
            &game_root.join("schematics/starter_house.litematic"),
            &gzip_nbt_schematic(4189),
        );
        write_file(
            &game_root.join("schematics/tower.schem"),
            &gzip_nbt_schematic(4189),
        );

        Self {
            instance_dir: instance_dir.to_path_buf(),
            game_root,
            mod_hashes,
        }
    }
}
