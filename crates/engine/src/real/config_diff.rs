use cap_fs_ext::{DirExt, FollowSymlinks, OpenOptionsFollowExt};
use cap_std::{
    ambient_authority,
    fs::{Dir, OpenOptions},
};
use carryover_types::*;
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write as _,
    io::{self, Read},
    path::{Path, PathBuf},
};

const MAX_FILE: u64 = 1024 * 1024;
const MAX_DIFF: usize = 2 * 1024 * 1024;
const MAX_ENTRIES: usize = 2000;
type Entries = BTreeMap<PathBuf, Option<ConfigSkipReason>>;

fn root(instance: &Instance) -> io::Result<Dir> {
    if !instance.root.is_absolute() || !instance.root.symlink_metadata()?.is_dir() {
        return Err(io::Error::other("expected a registered game directory"));
    }
    Dir::open_ambient_dir(&instance.root, ambient_authority())
}

fn walk(
    dir: &Dir,
    prefix: &Path,
    entries: &mut Entries,
    budget: &mut usize,
    truncated: &mut bool,
) -> io::Result<()> {
    // Bound both traversal and recursion, including trees with only directories.
    if prefix.components().count() >= 64 {
        *truncated = true;
        return Ok(());
    }
    for entry in dir.entries()? {
        if *budget == 0 {
            *truncated = true;
            break;
        }
        *budget -= 1;
        let name = entry?.file_name();
        let path = prefix.join(&name);
        let meta = dir.symlink_metadata(&name);
        match meta {
            Ok(m) if m.is_dir() => match dir.open_dir_nofollow(&name) {
                Ok(sub) => walk(&sub, &path, entries, budget, truncated)?,
                Err(_) => {
                    entries.insert(path, Some(ConfigSkipReason::Unreadable));
                }
            },
            Ok(m) if m.is_file() => {
                entries.insert(
                    path,
                    (m.len() > MAX_FILE).then_some(ConfigSkipReason::TooLarge),
                );
            }
            Ok(m) if m.is_symlink() => {
                entries.insert(path, Some(ConfigSkipReason::Symlink));
            }
            _ => {
                entries.insert(path, Some(ConfigSkipReason::Unreadable));
            }
        }
    }
    Ok(())
}

fn index(game: &Dir) -> io::Result<(Entries, bool)> {
    let mut out = BTreeMap::new();
    let mut truncated = false;
    let mut budget = MAX_ENTRIES * 2;
    match game.symlink_metadata("config") {
        Ok(m) if m.is_dir() => walk(
            &game.open_dir_nofollow("config")?,
            Path::new("config"),
            &mut out,
            &mut budget,
            &mut truncated,
        )?,
        Ok(m) if m.is_symlink() => {
            out.insert("config".into(), Some(ConfigSkipReason::Symlink));
        }
        Ok(_) => {
            out.insert("config".into(), Some(ConfigSkipReason::Unreadable));
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    Ok((out, truncated))
}

fn read(game: &Dir, path: &Path) -> Result<Vec<u8>, ConfigSkipReason> {
    let mut dir = game.try_clone().map_err(|_| ConfigSkipReason::Unreadable)?;
    let mut parts = path.iter().peekable();
    while let Some(name) = parts.next() {
        if parts.peek().is_some() {
            dir = dir
                .open_dir_nofollow(name)
                .map_err(|_| ConfigSkipReason::Unreadable)?;
            continue;
        }
        let metadata = dir
            .symlink_metadata(name)
            .map_err(|_| ConfigSkipReason::Unreadable)?;
        if metadata.is_symlink() {
            return Err(ConfigSkipReason::Symlink);
        }
        if !metadata.is_file() {
            return Err(ConfigSkipReason::Unreadable);
        }
        let mut opts = OpenOptions::new();
        opts.read(true).follow(FollowSymlinks::No);
        let file = dir
            .open_with(name, &opts)
            .map_err(|_| ConfigSkipReason::Unreadable)?;
        let mut bytes = Vec::new();
        file.take(MAX_FILE + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| ConfigSkipReason::Unreadable)?;
        return if bytes.len() as u64 > MAX_FILE {
            Err(ConfigSkipReason::TooLarge)
        } else {
            Ok(bytes)
        };
    }
    Err(ConfigSkipReason::Unreadable)
}

fn content(from: &[u8], to: &[u8], limit: usize) -> Option<ConfigChange> {
    if from == to {
        return None;
    }
    let (Ok(a), Ok(b)) = (std::str::from_utf8(from), std::str::from_utf8(to)) else {
        return Some(ConfigChange::Differs);
    };
    if a.contains('\0') || b.contains('\0') {
        return Some(ConfigChange::Differs);
    }
    let a: Vec<_> = a.split_inclusive('\n').collect();
    let b: Vec<_> = b.split_inclusive('\n').collect();
    let prefix = a.iter().zip(&b).take_while(|(a, b)| a == b).count();
    let suffix = a[prefix..]
        .iter()
        .rev()
        .zip(b[prefix..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let a = &a[prefix..a.len() - suffix];
    let b = &b[prefix..b.len() - suffix];
    let mut out = format!(
        "--- from\n+++ to\n@@ -{},{} +{},{} @@\n",
        prefix + usize::from(!a.is_empty()),
        a.len(),
        prefix + usize::from(!b.is_empty()),
        b.len()
    );
    for (sign, lines) in [('-', a), ('+', b)] {
        for line in lines {
            let end = if line.ends_with('\n') {
                ""
            } else {
                "\n\\ No newline at end of file\n"
            };
            if out.len() + 1 + line.len() + end.len() > limit {
                return Some(ConfigChange::Text {
                    unified_diff: if out.len() <= limit {
                        out
                    } else {
                        String::new()
                    },
                    truncated: true,
                });
            }
            write!(out, "{sign}{line}{end}").expect("String writes cannot fail");
        }
    }
    Some(ConfigChange::Text {
        unified_diff: out,
        truncated: false,
    })
}

pub(super) fn compare(from: &Instance, to: &Instance) -> Result<ConfigDiffResult, EngineError> {
    let failed = |e: io::Error| EngineError::Failed(format!("config comparison: {e}"));
    let a = root(from).map_err(failed)?;
    let b = root(to).map_err(failed)?;
    let (left, left_cut) = index(&a).map_err(failed)?;
    let (right, right_cut) = index(&b).map_err(failed)?;
    let paths: BTreeSet<_> = left.keys().chain(right.keys()).collect();
    let mut remaining = MAX_DIFF;
    let mut result = ConfigDiffResult {
        from: from.id.clone(),
        to: to.id.clone(),
        entries: vec![],
        truncated: left_cut || right_cut,
    };
    for path in paths {
        let change = match (left.get(path), right.get(path)) {
            (Some(Some(reason)), _) | (_, Some(Some(reason))) => Some(ConfigChange::Skipped {
                reason: reason.clone(),
            }),
            (Some(None), None) if !right_cut => Some(ConfigChange::OnlyFrom),
            (None, Some(None)) if !left_cut => Some(ConfigChange::OnlyTo),
            (Some(None), Some(None)) => match (read(&a, path), read(&b, path)) {
                (Ok(from), Ok(to)) => content(&from, &to, remaining),
                (Err(reason), _) | (_, Err(reason)) => Some(ConfigChange::Skipped { reason }),
            },
            _ => None,
        };
        if let Some(change) = change {
            if result.entries.len() == MAX_ENTRIES {
                result.truncated = true;
                break;
            }
            if let ConfigChange::Text {
                unified_diff,
                truncated,
            } = &change
            {
                remaining -= unified_diff.len();
                result.truncated |= *truncated;
            }
            result.entries.push(ConfigDiffEntry {
                path: path.clone(),
                change,
            });
        }
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn instance(id: &str, root: &Path) -> Instance {
        Instance {
            id: id.into(),
            name: id.into(),
            root: root.into(),
            launcher: Launcher::Folder,
            loader: Loader::Unknown,
            version: McVersion {
                release: "1.21".into(),
                data_version: None,
            },
        }
    }

    #[test]
    fn compares_text_and_binary_and_caps_input() {
        let a = tempfile::tempdir().unwrap();
        let b = tempfile::tempdir().unwrap();
        for t in [&a, &b] {
            fs::create_dir(t.path().join("config")).unwrap();
        }
        for (name, left, right) in [
            ("a.txt", &b"keep\nold\n"[..], &b"keep\nnew\n"[..]),
            ("b.bin", &b"\0a"[..], &b"\0b"[..]),
            ("equal.txt", &b"x"[..], &b"x"[..]),
        ] {
            fs::write(a.path().join("config").join(name), left).unwrap();
            fs::write(b.path().join("config").join(name), right).unwrap();
        }
        fs::File::create(a.path().join("config/big"))
            .unwrap()
            .set_len(MAX_FILE + 1)
            .unwrap();
        let result = compare(&instance("a", a.path()), &instance("b", b.path())).unwrap();
        assert_eq!(result.entries.len(), 3);
        assert!(
            matches!(&result.entries[0].change, ConfigChange::Text { unified_diff, truncated: false } if unified_diff.contains("-old\n+new\n"))
        );
        assert_eq!(result.entries[1].change, ConfigChange::Differs);
        assert_eq!(
            result.entries[2].change,
            ConfigChange::Skipped {
                reason: ConfigSkipReason::TooLarge
            }
        );
        assert!(matches!(
            content(b"old\n", b"new\n", 1),
            Some(ConfigChange::Text {
                truncated: true,
                ..
            })
        ));
    }

    #[cfg(unix)]
    #[test]
    fn skips_linked_config_tree() {
        let a = tempfile::tempdir().unwrap();
        let b = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(b.path(), a.path().join("config")).unwrap();
        let result = compare(&instance("a", a.path()), &instance("b", b.path())).unwrap();
        assert_eq!(
            result.entries[0].change,
            ConfigChange::Skipped {
                reason: ConfigSkipReason::Symlink
            }
        );
    }
}
