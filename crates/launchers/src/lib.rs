//! Read-only discovery. Explicit roots are also available for portable installations.
mod vanilla;

use carryover_types::{Instance, Launcher, Loader, McVersion};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    env, fs,
    path::{Path, PathBuf},
};

/// Preserve uncertainty before mapping to the v0.2 Instance contract.
#[derive(Default, Debug, PartialEq, Eq)]
pub struct Detected {
    pub loader: Option<Loader>,
    pub version: Option<String>,
}

fn instance(root: &Path, name: String, launcher: Launcher, detected: Detected) -> Instance {
    let absolute = root.canonicalize().unwrap_or_else(|_| root.to_owned());
    let digest = Sha256::digest(absolute.as_os_str().as_encoded_bytes());
    Instance {
        id: format!("game-{digest:x}"),
        root: root.to_owned(),
        name,
        launcher,
        // No mod loader filter is available for an unknown installation.
        loader: detected.loader.unwrap_or(Loader::Vanilla),
        version: McVersion {
            release: detected.version.unwrap_or_else(|| "unknown".into()),
            data_version: None,
        },
    }
}

fn json(path: &Path) -> Option<Value> {
    if !path.is_file() {
        return None;
    }
    let bytes = fs::read(path).ok()?;
    serde_json::from_slice(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes)).ok()
}

fn cfg(path: &Path, key: &str) -> Option<String> {
    if !path.is_file() {
        return None;
    }
    fs::read_to_string(path)
        .ok()?
        .trim_start_matches('\u{feff}')
        .lines()
        .find_map(|line| {
            let (k, v) = line.split_once('=')?;
            let value = v.trim().trim_matches('"');
            (k.trim() == key && !value.is_empty()).then(|| value.to_owned())
        })
}

fn directories(root: &Path) -> Vec<PathBuf> {
    let mut dirs: Vec<_> = fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|item| item.file_type().is_ok_and(|t| t.is_dir()))
        .map(|item| item.path())
        .collect();
    dirs.sort();
    dirs
}

fn label(path: &Path) -> String {
    let name = path.file_name().unwrap_or(path.as_os_str());
    name.to_str()
        .map(str::to_owned)
        .unwrap_or_else(|| format!("{name:?}"))
}

pub fn prism_metadata(dir: &Path) -> Detected {
    let mut result = Detected::default();
    let Some(pack) = json(&dir.join("mmc-pack.json")) else {
        return result;
    };
    let Some(components) = pack["components"].as_array() else {
        return result;
    };
    for item in components {
        match item["uid"].as_str().unwrap_or_default() {
            "net.minecraft" => {
                result.version = item["version"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
            }
            "net.fabricmc.fabric-loader" => result.loader = Some(Loader::Fabric),
            "org.quiltmc.quilt-loader" => result.loader = Some(Loader::Quilt),
            "net.minecraftforge" => result.loader = Some(Loader::Forge),
            "net.neoforged" | "net.neoforged.neoforge" => result.loader = Some(Loader::NeoForge),
            _ => {}
        }
    }
    if result.version.is_some() {
        result.loader.get_or_insert(Loader::Vanilla);
    }
    result
}

/// Takes the Prism data directory, not its instances subdirectory.
pub fn prism(root: &Path) -> Vec<Instance> {
    let dir =
        cfg(&root.join("prismlauncher.cfg"), "InstanceDir").unwrap_or_else(|| "instances".into());
    directories(&root.join(dir))
        .into_iter()
        .filter_map(|dir| {
            let game = [".minecraft", "minecraft"]
                .map(|sub| dir.join(sub))
                .into_iter()
                .find(|p| p.is_dir())?;
            let name = cfg(&dir.join("instance.cfg"), "name").unwrap_or_else(|| label(&dir));
            Some(instance(&game, name, Launcher::Prism, prism_metadata(&dir)))
        })
        .collect()
}

pub use vanilla::vanilla_metadata;

pub fn vanilla(root: &Path) -> Vec<Instance> {
    if !root.is_dir() {
        return vec![];
    }
    vec![instance(
        root,
        "Minecraft".into(),
        Launcher::Vanilla,
        vanilla_metadata(root),
    )]
}

pub fn folder(root: &Path) -> Vec<Instance> {
    folder_with(root, Detected::default()).into_iter().collect()
}

pub fn folder_with(root: &Path, metadata: Detected) -> Option<Instance> {
    (root.join("mods").is_dir()
        || root.join("saves").is_dir()
        || root.join("options.txt").is_file())
    .then(|| instance(root, label(root), Launcher::Folder, metadata))
}

fn discover_at(os: &str, base: &Path) -> Vec<Instance> {
    let (prism_dirs, game) = match os {
        "windows" => (vec!["PrismLauncher"], ".minecraft"),
        "macos" => (
            vec!["Library/Application Support/PrismLauncher"],
            "Library/Application Support/minecraft",
        ),
        "linux" => (
            vec![
                ".local/share/PrismLauncher",
                ".var/app/org.prismlauncher.PrismLauncher/data/PrismLauncher",
            ],
            ".minecraft",
        ),
        _ => return vec![],
    };
    let mut ids = std::collections::HashSet::new();
    prism_dirs
        .into_iter()
        .flat_map(|dir| prism(&base.join(dir)))
        .chain(vanilla(&base.join(game)))
        .filter(|item| ids.insert(item.id.clone()))
        .collect()
}

/// Discover standard installations. Pass the returned list to RealEngine::new.
pub fn discover() -> Vec<Instance> {
    let key = if cfg!(windows) { "APPDATA" } else { "HOME" };
    env::var_os(key)
        .filter(|base| !base.is_empty())
        .map(|base| discover_at(env::consts::OS, Path::new(&base)))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests;
