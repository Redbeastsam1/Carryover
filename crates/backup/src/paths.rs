//! All plan and manifest paths are portable relative paths. Actual I/O uses
//! directory capabilities, including the final rename and unlink.
use super::*;
use cap_std::fs::{Metadata, OpenOptions};
use std::path::Component;
use unicode_normalization::UnicodeNormalization;

pub(crate) fn key(path: &Path) -> io::Result<String> {
    let s = path
        .to_str()
        .ok_or_else(|| bad("path cannot be represented in a manifest"))?;
    #[cfg(windows)]
    let s = s.replace('/', "\\");
    Ok(s.nfkc().flat_map(char::to_uppercase).collect())
}

pub(crate) fn relative(path: &Path) -> io::Result<()> {
    if path.as_os_str().is_empty() {
        return Err(bad("missing relative path"));
    }
    for part in path.components() {
        let Component::Normal(name) = part else {
            return Err(bad("absolute or traversing path"));
        };
        let s = key(Path::new(name))?;
        let stem = s.split('.').next().unwrap_or_default().trim_end();
        let device = matches!(stem, "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$")
            || ["COM", "LPT"].iter().any(|prefix| {
                stem.strip_prefix(prefix)
                    .is_some_and(|n| n.len() == 1 && n.as_bytes()[0].is_ascii_digit())
            });
        if device
            || s.ends_with([' ', '.'])
            || s.contains(['/', '\\', ':', '<', '>', '"', '|', '?', '*'])
            || s.chars().any(char::is_control)
        {
            return Err(bad("unsafe file name"));
        }
    }
    Ok(())
}

pub(crate) fn link(m: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use cap_std::fs::MetadataExt;
        if m.file_attributes() & 0x400 != 0 {
            return true;
        }
    }
    m.file_type().is_symlink()
}

/// No link components, even if their current targets happen to be internal.
pub(crate) fn inspect(dir: &Dir, path: &Path) -> io::Result<Option<Metadata>> {
    relative(path)?;
    let mut current = PathBuf::new();
    for part in path.components() {
        current.push(part);
        let m = match dir.symlink_metadata(&current) {
            Ok(m) => m,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        if link(&m) || !(m.is_file() || m.is_dir()) {
            return Err(bad("link or special file in path"));
        }
        if current == path {
            return Ok(Some(m));
        }
        if !m.is_dir() {
            return Err(bad("non-directory parent"));
        }
    }
    Err(bad("empty path"))
}

pub(crate) fn anchor(path: &Path) -> io::Result<Dir> {
    Dir::open_ambient_dir(path, cap_std::ambient_authority())
}

pub(crate) fn root(path: &Path) -> io::Result<PathBuf> {
    if !path.is_absolute() || !path.symlink_metadata()?.is_dir() {
        return Err(bad("expected an absolute directory root"));
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if path.symlink_metadata()?.file_attributes() & 0x400 != 0 {
            return Err(bad("reparse point at directory root"));
        }
    }
    path.canonicalize()
}

pub(crate) fn separate(a: &Path, b: &Path) -> io::Result<()> {
    let aa = PathBuf::from(key(a)?);
    let bb = PathBuf::from(key(b)?);
    if aa.starts_with(&bb) || bb.starts_with(&aa) {
        return Err(bad("roots must be disjoint"));
    }
    Ok(())
}

/// Lock existing files only, without creating or truncating session.lock.
pub(crate) fn locks(dir: &Dir) -> io::Result<Vec<std::fs::File>> {
    let mut names = vec![PathBuf::from("session.lock")];
    if inspect(dir, Path::new("saves"))?.is_some() {
        for entry in dir.read_dir("saves")? {
            let path = Path::new("saves").join(entry?.file_name());
            if inspect(dir, &path)?.is_some_and(|m| m.is_dir()) {
                names.push(path.join("session.lock"))
            }
        }
    }
    let mut result = vec![];
    for name in names {
        if inspect(dir, &name)?.is_none() {
            continue;
        }
        let file = dir
            .open_with(name, OpenOptions::new().read(true).write(true))?
            .into_std();
        file.try_lock().map_err(io::Error::from)?;
        // Darwin arbitrates flock and Java FileChannel's POSIX locks together.
        // Taking both would conflict with our own exclusive lock. Linux needs
        // both because its local flock and fcntl locks are independent.
        #[cfg(all(unix, not(target_os = "macos")))]
        rustix::fs::fcntl_lock(&file, rustix::fs::FlockOperation::NonBlockingLockExclusive)?;
        result.push(file);
    }
    Ok(result)
}
