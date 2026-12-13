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
    retry_io(path, || dir.open(path))
        .and_then(|file| stream(file, io::sink(), |_| Ok(())).map(Some))
}

struct Temporary<'a> {
    parent: &'a Dir,
    name: PathBuf,
}
impl Drop for Temporary<'_> {
    fn drop(&mut self) {
        let _ = retry_io(&self.name, || self.parent.remove_file(&self.name));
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
    stage(
        dir,
        path,
        previous,
        |file| stream(reader, file, progress),
        |parent, temp, actual| {
            before_commit(parent, temp)?;
            if actual != expected {
                return Err(verification(
                    "temporary file failed SHA-256 or size verification",
                ));
            }
            Ok(())
        },
    )
}

fn stage(
    dir: &Dir,
    path: &Path,
    previous: Option<&DigestInfo>,
    write: impl FnOnce(&mut cap_std::fs::File) -> io::Result<DigestInfo>,
    ready: impl FnOnce(&Dir, &Path, &DigestInfo) -> io::Result<()>,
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
    let handle = retry_io(path, || parent.open_with(&temp, &options))?;
    let tmp = Temporary {
        parent: &parent,
        name: temp,
    };
    let mut file = handle;
    let actual = write(&mut file)?;
    file.sync_all()?;
    drop(file);
    ready(&parent, &tmp.name, &actual)?;
    if digest(&parent, &tmp.name)?.as_ref() != Some(&actual) {
        return Err(verification(
            "temporary file failed SHA-256 or size verification",
        ));
    }
    if digest(&parent, name)?.as_ref() != previous {
        return Err(bad("destination changed during copy"));
    }
    if previous.is_some() {
        retry_io(path, || parent.rename(&tmp.name, &parent, name))?;
    } else {
        // Atomic no-clobber publication. Both names are in the same directory.
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        retry_io(path, || {
            rustix::fs::renameat_with(
                &parent,
                &tmp.name,
                &parent,
                name,
                rustix::fs::RenameFlags::NOREPLACE,
            )
            .map_err(io::Error::from)
        })?;
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        retry_io(path, || parent.hard_link(&tmp.name, &parent, name))?;
    }
    Ok(())
}

impl Manifest {
    pub(super) fn download(
        &mut self,
        i: usize,
        dst: &Dir,
        snap: &Dir,
        events: &dyn Events,
    ) -> io::Result<()> {
        let r = &self.records[i];
        let Input::Download { url, sha, size } = &r.input else {
            return Err(bad("not a download"));
        };
        let (url, sha, size, id) = (url.clone(), sha.clone(), *size, r.action_id.clone());
        let path = r.destination.clone();
        let before = r.before.clone();
        stage(
            dst,
            &path,
            before.as_ref(),
            |file| {
                let mut strong = sha2::Sha512::new();
                let mut hash = Sha256::new();
                let mut bytes = 0u64;
                events.download(&url, size, &mut |chunk| {
                    check_cancel(events)?;
                    bytes = bytes.saturating_add(chunk.len() as u64);
                    if bytes > 256 * 1024 * 1024 || (size > 0 && bytes > size) {
                        return Err(verification("download size verification failed"));
                    }
                    file.write_all(chunk)?;
                    strong.update(chunk);
                    hash.update(chunk);
                    progress(events, &id, ProgressUnit::Bytes, bytes, size);
                    Ok(())
                })?;
                if bytes == 0
                    || (size > 0 && bytes != size)
                    || !format!("{:x}", strong.finalize()).eq_ignore_ascii_case(&sha)
                {
                    return Err(verification("download SHA-512 or size verification failed"));
                }
                Ok(DigestInfo {
                    bytes,
                    sha256: format!("{:x}", hash.finalize()),
                })
            },
            |_, _, after| {
                check_cancel(events)?;
                self.records[i].after = Some(after.clone());
                self.records[i].state = State::Pending;
                self.save(snap)
            },
        )
    }
}
