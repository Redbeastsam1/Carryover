use super::*;
use cap_std::fs::OpenOptions;
use sha2::{Digest, Sha256};
use std::io::{Read, Write};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct DigestInfo {
    pub sha256: String,
    pub bytes: u64,
}

fn stream(
    mut reader: impl Read,
    mut out: impl Write,
    mut progress: impl FnMut(u64) -> io::Result<()>,
) -> io::Result<DigestInfo> {
    let mut hash = Sha256::new();
    let mut bytes = 0;
    let mut buffer = [0u8; 65536];
    loop {
        let n = reader.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        hash.update(&buffer[..n]);
        out.write_all(&buffer[..n])?;
        bytes += n as u64;
        progress(bytes)?;
    }
    Ok(DigestInfo {
        sha256: format!("{:x}", hash.finalize()),
        bytes,
    })
}

pub(crate) fn hash(data: &[u8]) -> DigestInfo {
    DigestInfo {
        sha256: format!("{:x}", Sha256::digest(data)),
        bytes: data.len() as u64,
    }
}

pub(crate) fn digest(dir: &Dir, path: &Path) -> io::Result<Option<DigestInfo>> {
    let Some(m) = inspect(dir, path)? else {
        return Ok(None);
    };
    if !m.is_file() {
        return Err(bad("expected a regular file"));
    }
    stream(dir.open(path)?, io::sink(), |_| Ok(())).map(Some)
}

struct Temporary<'a> {
    parent: &'a Dir,
    name: PathBuf,
}
impl Drop for Temporary<'_> {
    fn drop(&mut self) {
        let _ = self.parent.remove_file(&self.name);
    }
}

pub(crate) fn publish(
    dir: &Dir,
    path: &Path,
    reader: impl Read,
    expected: &DigestInfo,
    previous: Option<&DigestInfo>,
    progress: impl FnMut(u64) -> io::Result<()>,
    before_commit: impl FnOnce(&Dir, &Path) -> io::Result<()>,
) -> io::Result<()> {
    relative(path)?;
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let parent = dir.open_dir(parent)?;
    let name = Path::new(path.file_name().ok_or_else(|| bad("missing filename"))?);
    let temp = PathBuf::from(format!(".carryover-tmp-{}", uuid::Uuid::new_v4()));
    let mut options = OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(unix)]
    {
        use cap_std::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let handle = parent.open_with(&temp, &options)?;
    let tmp = Temporary {
        parent: &parent,
        name: temp,
    };
    let mut file = handle;
    let actual = stream(reader, &mut file, progress)?;
    file.sync_all()?;
    drop(file);
    before_commit(&parent, &tmp.name)?;
    if &actual != expected || digest(&parent, &tmp.name)?.as_ref() != Some(expected) {
        return Err(bad("temporary file failed SHA-256 or size verification"));
    }
    if digest(&parent, name)?.as_ref() != previous {
        return Err(bad("destination changed during copy"));
    }
    if previous.is_some() {
        parent.rename(&tmp.name, &parent, name)?;
    } else {
        // Atomic no-clobber publication. Both names are in the same directory.
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        rustix::fs::renameat_with(
            &parent,
            &tmp.name,
            &parent,
            name,
            rustix::fs::RenameFlags::NOREPLACE,
        )?;
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        parent.hard_link(&tmp.name, &parent, name)?;
    }
    Ok(())
}
