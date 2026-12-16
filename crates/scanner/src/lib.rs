//! Read-only, non-recursive mod discovery. Never extract archive paths.
mod metadata;

use carryover_types::Loader;
use sha1::{Digest, Sha1};
use sha2::Sha512;
use std::{
    fs::{self, File},
    io::{self, Read, Seek},
    path::{Path, PathBuf},
};
use zip::ZipArchive;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Environment {
    Client,
    Server,
    Both,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dependency {
    pub id: String,
    /// Original loader-specific relation (depends, recommends, breaks, etc.).
    pub relation: String,
    pub versions: Vec<String>,
    pub side: Option<Environment>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModMeta {
    pub id: String,
    pub name: String,
    pub version: String,
    pub loader: Loader,
    pub dependencies: Vec<Dependency>,
    pub provides: Vec<String>,
    pub minecraft_versions: Vec<String>,
    pub environment: Option<Environment>,
}

#[derive(Debug)]
pub struct Jar {
    pub sha1: String,
    pub sha512: String,
    /// A single archive can declare several mods or support several loaders.
    pub mods: Vec<ModMeta>,
}

#[derive(Debug)]
pub struct ScanEntry {
    pub path: PathBuf,
    pub result: io::Result<Jar>,
}

pub fn scan_mods(folder: &Path) -> io::Result<Vec<ScanEntry>> {
    if !folder.symlink_metadata()?.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "expected a mods directory, not a link",
        ));
    }
    let mut entries = Vec::new();
    for item in fs::read_dir(folder)? {
        let path = match item {
            Ok(entry) => entry.path(),
            Err(e) => {
                entries.push(ScanEntry {
                    path: folder.to_owned(),
                    result: Err(e),
                });
                continue;
            }
        };
        if path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("jar"))
        {
            entries.push(ScanEntry {
                result: read_jar(&path),
                path,
            });
        }
    }
    entries.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(entries)
}

pub fn read_jar(path: &Path) -> io::Result<Jar> {
    if !path.symlink_metadata()?.is_file() {
        return Err(invalid("expected a regular jar file"));
    }
    let mut file = File::open(path)?;
    let mut one = Sha1::new();
    let mut full = Sha512::new();
    let mut buf = [0; 32768];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        one.update(&buf[..n]);
        full.update(&buf[..n]);
    }
    file.rewind()?;
    let mut archive = ZipArchive::new(file)?;
    let mut mods = Vec::new();
    for (name, loader) in [
        ("fabric.mod.json", Loader::Fabric),
        ("quilt.mod.json", Loader::Quilt),
        ("META-INF/neoforge.mods.toml", Loader::NeoForge),
        ("META-INF/mods.toml", Loader::Forge),
        ("mcmod.info", Loader::Forge),
    ] {
        if let Some(data) = member(&mut archive, name)? {
            mods.extend(
                metadata::parse(&data, loader, name)
                    .map_err(|e| invalid(format!("{name}: {e}")))?,
            );
        }
    }
    if mods.is_empty() {
        return Err(invalid("no supported mod metadata"));
    }
    if mods.iter().any(|m| m.version == "${file.jarVersion}") {
        if let Some(manifest) = member(&mut archive, "META-INF/MANIFEST.MF")? {
            if let Some(version) = manifest
                .lines()
                .find_map(|line| line.strip_prefix("Implementation-Version: "))
            {
                for item in &mut mods {
                    if item.version == "${file.jarVersion}" {
                        item.version = version.trim().to_owned()
                    }
                }
            }
        }
    }
    Ok(Jar {
        sha1: format!("{:x}", one.finalize()),
        sha512: format!("{:x}", full.finalize()),
        mods,
    })
}

fn member(archive: &mut ZipArchive<File>, name: &str) -> io::Result<Option<String>> {
    const LIMIT: u64 = 1024 * 1024;
    let file = match archive.by_name(name) {
        Ok(file) => file,
        Err(zip::result::ZipError::FileNotFound) => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    let mut value = String::new();
    if file.take(LIMIT + 1).read_to_string(&mut value)? > LIMIT as usize {
        return Err(invalid("metadata exceeds 1 MiB"));
    }
    Ok(Some(value))
}

fn invalid(reason: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, reason.into())
}
