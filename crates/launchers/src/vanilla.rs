use super::{directories, json, Detected};
use carryover_types::Loader;
use serde_json::Value;
use std::path::Path;

fn loader(value: &str) -> Option<Loader> {
    let lower = value.to_ascii_lowercase();
    if lower.contains("neoforge") || lower.contains("neoforged") {
        Some(Loader::NeoForge)
    } else if lower.contains("quilt-loader") || lower.contains("quiltmc") {
        Some(Loader::Quilt)
    } else if lower.contains("fabric-loader") || lower.contains("fabricmc") {
        Some(Loader::Fabric)
    } else if lower.contains("forge") {
        Some(Loader::Forge)
    } else {
        None
    }
}

fn release(id: &str) -> Option<&str> {
    // Fabric/Quilt loader versions precede the game version. Forge usually
    // puts the Minecraft release first. Avoid mistaking loader builds for it.
    let part = if id.starts_with("fabric-loader-") || id.starts_with("quilt-loader-") {
        id.rsplit('-').next()?
    } else {
        id.split('-').next()?
    };
    let major = part.split('.').next()?.parse::<u32>().ok()?;
    (part.contains('.')
        && (major == 1 || major >= 26)
        && part
            .split('.')
            .all(|v| !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit())))
    .then_some(part)
}

fn selected(root: &Path) -> Option<String> {
    let doc = json(&root.join("launcher_profiles.json"))?;
    let profiles = doc["profiles"].as_object()?;
    let active = doc["selectedProfile"]
        .as_str()
        .and_then(|id| profiles.get(id))
        .or_else(|| {
            let mut candidates = profiles.values().filter(|p| p["lastVersionId"].is_string());
            let first = candidates.next()?;
            if candidates.next().is_none() {
                return Some(first);
            }
            profiles
                .values()
                .filter(|p| p["lastVersionId"].is_string() && p["lastUsed"].is_string())
                .max_by_key(|p| p["lastUsed"].as_str())
        })?;
    active["lastVersionId"]
        .as_str()
        .filter(|id| !id.is_empty())
        .map(str::to_owned)
}

pub fn vanilla_metadata(root: &Path) -> Detected {
    let versions = directories(&root.join("versions"));
    let profile = selected(root);
    // Resolve IDs only against enumerated directories, never as paths from JSON.
    let specific = profile
        .as_deref()
        .filter(|id| !matches!(*id, "latest-release" | "latest-snapshot"));
    let dir = match specific {
        Some(id) => versions
            .iter()
            .find(|path| path.file_name().is_some_and(|name| name == id)),
        None if versions.len() == 1 => versions.first(),
        None => None,
    };
    let Some(id) = specific.or_else(|| dir?.file_name()?.to_str()) else {
        return Detected::default();
    };
    let doc = dir
        .and_then(|path| json(&path.join(format!("{id}.json"))))
        .unwrap_or(Value::Null);
    let detected = doc["libraries"]
        .as_array()
        .and_then(|libs| libs.iter().find_map(|lib| loader(lib["name"].as_str()?)))
        .or_else(|| loader(id));
    let inherited = doc["inheritsFrom"].as_str().filter(|v| !v.is_empty());
    let version = inherited
        .or_else(|| {
            let declared = doc["id"].as_str()?;
            (detected.is_none() && matches!(doc["type"].as_str(), Some("release" | "snapshot")))
                .then_some(declared)
        })
        .or_else(|| release(id));
    Detected {
        loader: detected
            .or_else(|| (version.is_some() && inherited.is_none()).then_some(Loader::Vanilla)),
        version: version.map(str::to_owned),
    }
}
