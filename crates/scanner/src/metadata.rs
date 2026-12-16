use super::{invalid, Dependency, Environment, Loader, ModMeta};
use serde_json::Value;
use std::io;

fn text(v: &Value) -> Option<&str> {
    v.as_str().map(str::trim).filter(|s| !s.is_empty())
}

fn side(v: &Value) -> Option<Environment> {
    match text(v)?.to_ascii_lowercase().as_str() {
        "client" => Some(Environment::Client),
        "server" | "dedicated_server" => Some(Environment::Server),
        "*" | "both" | "universal" => Some(Environment::Both),
        _ => None,
    }
}

fn ranges(v: &Value) -> Vec<String> {
    match v {
        Value::String(s) => vec![s.clone()],
        Value::Array(a) => a.iter().flat_map(ranges).collect(),
        Value::Object(_) => vec![v.to_string()],
        _ => vec![],
    }
}

fn base(data: &Value, loader: Loader, id_field: &str) -> io::Result<ModMeta> {
    let id = text(&data[id_field]).ok_or_else(|| invalid("missing mod ID"))?;
    let name = text(&data["displayName"])
        .or_else(|| text(&data["name"]))
        .or_else(|| text(&data["metadata"]["name"]))
        .unwrap_or(id);
    let version = text(&data["version"]).unwrap_or("unknown");
    Ok(ModMeta {
        id: id.into(),
        name: name.into(),
        version: version.into(),
        loader,
        environment: side(&data["environment"]),
        dependencies: vec![],
        provides: data["provides"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|entry| text(entry).or_else(|| text(&entry["id"])))
            .map(str::to_owned)
            .collect(),
        minecraft_versions: vec![],
    })
}

fn add(
    meta: &mut ModMeta,
    id: &str,
    relation: &str,
    versions: Vec<String>,
    side: Option<Environment>,
) {
    if id == "minecraft" && matches!(relation, "depends" | "required" | "requires") {
        meta.minecraft_versions.extend(versions.iter().cloned());
    }
    meta.dependencies.push(Dependency {
        id: id.into(),
        relation: relation.into(),
        versions,
        side,
    });
}

fn fabric(root: &Value) -> io::Result<ModMeta> {
    let mut meta = base(root, Loader::Fabric, "id")?;
    for relation in [
        "depends",
        "recommends",
        "suggests",
        "conflicts",
        "breaks",
        "requires",
    ] {
        if let Some(items) = root[relation].as_object() {
            for (id, versions) in items {
                add(&mut meta, id, relation, ranges(versions), None)
            }
        }
    }
    Ok(meta)
}

fn quilt_dep(meta: &mut ModMeta, relation: &str, item: &Value) {
    if let Some(group) = item.as_array() {
        for dep in group {
            quilt_dep(meta, relation, dep)
        }
    } else if let Some(id) = text(item).or_else(|| text(&item["id"])) {
        let relation = if item["optional"] == true {
            "optional"
        } else {
            relation
        };
        add(meta, id, relation, ranges(&item["versions"]), None)
    }
}

fn quilt(root: &Value) -> io::Result<ModMeta> {
    let data = &root["quilt_loader"];
    let mut meta = base(data, Loader::Quilt, "id")?;
    meta.environment = side(&root["minecraft"]["environment"]).or(meta.environment);
    for key in ["depends", "breaks"] {
        quilt_dep(&mut meta, key, &data[key])
    }
    Ok(meta)
}

fn forge(root: &Value, loader: Loader) -> io::Result<Vec<ModMeta>> {
    let rows = root["mods"]
        .as_array()
        .ok_or_else(|| invalid("missing mods array"))?;
    rows.iter()
        .map(|row| {
            let mut meta = base(row, loader, "modId")?;
            if let Some(deps) = root["dependencies"][&meta.id].as_array() {
                for dep in deps {
                    let Some(id) = text(&dep["modId"]) else {
                        continue;
                    };
                    let relation = text(&dep["type"]).unwrap_or(if dep["mandatory"] == false {
                        "optional"
                    } else {
                        "required"
                    });
                    add(
                        &mut meta,
                        id,
                        relation,
                        ranges(&dep["versionRange"]),
                        side(&dep["side"]),
                    );
                }
            }
            Ok(meta)
        })
        .collect()
}

fn legacy(row: &Value) -> io::Result<ModMeta> {
    let mut meta = base(row, Loader::Forge, "modid")?;
    meta.minecraft_versions = ranges(&row["mcversion"]);
    if row["clientSideOnly"] == true {
        meta.environment = Some(Environment::Client)
    }
    if row["serverSideOnly"] == true {
        meta.environment = Some(Environment::Server)
    }
    for field in ["requiredMods", "dependencies", "dependants"] {
        for spec in ranges(&row[field]) {
            for entry in spec.split(';').map(str::trim).filter(|s| !s.is_empty()) {
                let (relation, dep) = entry.split_once(':').unwrap_or((field, entry));
                let (id, versions) = match dep.split_once('@') {
                    Some((id, v)) => (id, vec![v.into()]),
                    None => (dep, vec![]),
                };
                add(&mut meta, id, relation, versions, None);
            }
        }
    }
    Ok(meta)
}

// Some Fabric descriptors contain literal line breaks in a quoted description.
// Retry only failed parses, preserving existing escapes and structural whitespace.
fn escape_line_breaks(data: &str) -> String {
    let mut output = String::with_capacity(data.len());
    let mut quoted = false;
    let mut escaped = false;
    for ch in data.chars() {
        if escaped {
            escaped = false;
        } else if ch == '"' {
            quoted = !quoted;
        } else if quoted {
            match ch {
                '\\' => escaped = true,
                '\n' => {
                    output.push_str("\\n");
                    continue;
                }
                '\r' => {
                    output.push_str("\\r");
                    continue;
                }
                _ => {}
            }
        }
        output.push(ch);
    }
    output
}

pub fn parse(data: &str, loader: Loader, name: &str) -> io::Result<Vec<ModMeta>> {
    let data = data.trim_start_matches('\u{feff}');
    if name.ends_with(".toml") {
        let root = toml::from_str(data).map_err(|e| invalid(e.message()))?;
        return forge(&root, loader);
    }
    let root: Value = match serde_json::from_str(data) {
        Ok(value) => value,
        Err(original) if loader == Loader::Fabric => {
            serde_json::from_str(&escape_line_breaks(data))
                .map_err(|_| invalid(original.to_string()))?
        }
        Err(error) => return Err(invalid(error.to_string())),
    };
    match loader {
        Loader::Fabric => Ok(vec![fabric(&root)?]),
        Loader::Quilt => Ok(vec![quilt(&root)?]),
        _ => match root.as_array().or_else(|| root["modList"].as_array()) {
            Some(rows) => rows.iter().map(legacy).collect(),
            None => Ok(vec![legacy(&root)?]),
        },
    }
}
