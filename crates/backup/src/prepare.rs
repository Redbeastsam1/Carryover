use super::*;

pub(crate) struct Preview {
    pub source: PathBuf,
    pub destination: PathBuf,
    pub destination_id: String,
    pub records: Vec<Record>,
    pub warnings: Vec<Warning>,
    pub resolved: BTreeMap<String, PathBuf>,
    pub fingerprint: String,
}

fn occupied(dir: &Dir, path: &Path) -> io::Result<bool> {
    let mut parent = PathBuf::new();
    for part in path.components() {
        let next = parent.join(part);
        let entries = if parent.as_os_str().is_empty() {
            dir.entries()?
        } else {
            dir.read_dir(&parent)?
        };
        let mut found = false;
        for item in entries {
            let name = item?.file_name();
            if name == part.as_os_str() {
                found = true;
            } else if key(Path::new(&name))? == key(Path::new(part.as_os_str()))? {
                return Err(bad("destination aliases an existing name"));
            }
        }
        if !found {
            return Ok(false);
        }
        inspect(dir, &next)?;
        parent = next;
    }
    Ok(true)
}

fn unique(dir: &Dir, path: &Path, reserved: &BTreeSet<String>) -> io::Result<PathBuf> {
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .ok_or_else(|| bad("missing stem"))?;
    let extension = path
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| format!(".{s}"))
        .unwrap_or_default();
    for i in 1..=10000 {
        let next = path.with_file_name(format!("{stem} ({i}){extension}"));
        if !reserved.contains(&key(&next)?) && !occupied(dir, &next)? {
            return Ok(next);
        }
    }
    Err(bad("no available CopyAs name"))
}

struct Builder<'a> {
    source: &'a Dir,
    destination: &'a Dir,
    policy: ConflictPolicy,
    records: Vec<Record>,
    warnings: Vec<Warning>,
    reserved: BTreeSet<String>,
    // Every spelling, including implicit parents, must be unique under folding.
    names: BTreeMap<String, (PathBuf, bool)>,
}

impl Builder<'_> {
    fn reserve(&mut self, path: &Path, directory: bool) -> io::Result<()> {
        let mut p = PathBuf::new();
        for part in path.components() {
            p.push(part);
            let is_dir = p != path || directory;
            let id = key(&p)?;
            if let Some((old, dir)) = self.names.get(&id) {
                if old != &p || *dir != is_dir || (p == path && self.reserved.contains(&id)) {
                    return Err(bad("overlapping or case/Unicode-colliding destinations"));
                }
            }
            self.names.insert(id, (p.clone(), is_dir));
        }
        self.reserved.insert(key(path)?);
        Ok(())
    }

    fn expand(&mut self, a: &Action, src: &Path, dst: &Path) -> io::Result<()> {
        relative(dst)?;
        if key(dst)?.split(['/', '\\']).next_back() == Some("SESSION.LOCK") {
            return Err(bad("session locks are reserved"));
        }
        let (kind, input, directory) = match &a.kind {
            ActionKind::Copy | ActionKind::Overwrite | ActionKind::CopyAs => {
                let m = inspect(self.source, src)?.ok_or_else(|| bad("missing copy source"))?;
                let kind = match a.kind {
                    ActionKind::Overwrite => "overwrite",
                    ActionKind::CopyAs => "copy_as",
                    _ => "copy",
                };
                (kind, Input::File(src.to_owned()), m.is_dir())
            }
            ActionKind::Delete => ("delete", Input::None, false),
            ActionKind::Create => ("create", Input::None, true),
            ActionKind::WriteFile { content } => {
                ("write_file", Input::Bytes(content.clone()), false)
            }
            _ => return Err(bad("unsupported operation")),
        };
        let exists = occupied(self.destination, dst)?;
        if matches!(a.kind, ActionKind::Delete)
            && (!exists || self.policy != ConflictPolicy::Overwrite)
        {
            return Err(bad(
                "delete requires an existing file and explicit overwrite policy",
            ));
        }
        if exists && self.policy == ConflictPolicy::Skip && !matches!(a.kind, ActionKind::CopyAs) {
            return Ok(());
        }
        if exists && inspect(self.destination, dst)?.is_none_or(|m| m.is_dir() != directory) {
            return Err(bad("file/directory conflict"));
        }
        self.reserve(dst, directory)?;
        let before = if exists && !directory {
            digest(self.destination, dst)?
        } else {
            None
        };
        let after = match &input {
            Input::File(path) if !directory => {
                Some(digest(self.source, path)?.ok_or_else(|| bad("missing source"))?)
            }
            Input::Bytes(data) => Some(hash(data)),
            _ => None,
        };
        self.records.push(Record {
            action_id: a.id.clone(),
            kind: kind.into(),
            destination: dst.to_owned(),
            directory,
            existed_before: exists,
            before,
            after,
            backup_file: None,
            applied: false,
            undone: false,
            input,
        });
        if directory && !matches!(a.kind, ActionKind::Create) {
            let mut children = self
                .source
                .read_dir(src)?
                .map(|e| e.map(|i| i.file_name()))
                .collect::<io::Result<Vec<_>>>()?;
            children.sort();
            for name in children {
                let child = src.join(&name);
                if link(&self.source.symlink_metadata(&child)?) {
                    self.warnings.push(Warning::SymlinkSkipped {
                        action_id: a.id.clone(),
                        relative_path: child,
                    });
                    continue;
                }
                // World locks are local to a running game and never portable.
                if key(Path::new(&name))? == "SESSION.LOCK" {
                    continue;
                }
                self.expand(a, &child, &dst.join(name))?;
            }
        }
        Ok(())
    }
}

pub(crate) fn prepare(instances: &[Instance], plan: &Plan) -> io::Result<Preview> {
    let Destination::Existing(id) = &plan.request.to else {
        return Err(bad("only existing destinations are supported"));
    };
    let source = registered(instances, &plan.request.from)?;
    let destination = registered(instances, id)?;
    separate(&source, &destination)?;
    let src = anchor(&source)?;
    let dst = anchor(&destination)?;
    let mut builder = Builder {
        source: &src,
        destination: &dst,
        policy: plan.request.conflict_policy,
        records: vec![],
        warnings: vec![],
        reserved: BTreeSet::new(),
        names: BTreeMap::new(),
    };
    let mut ids = BTreeSet::new();
    let mut resolved = BTreeMap::new();
    let mut normalized = plan.clone();
    normalized.fingerprint.clear();
    for a in &mut normalized.actions {
        a.selected = false;
        if a.id.is_empty() || !ids.insert(a.id.clone()) {
            return Err(bad("action IDs must be unique"));
        }
        if matches!(a.kind, ActionKind::Skip) {
            continue;
        }
        relative(&a.destination)?;
        if !a.source.as_os_str().is_empty() {
            inspect(&src, &a.source)?;
        }
        let mut target = a.destination.clone();
        if (matches!(a.kind, ActionKind::CopyAs) || builder.policy == ConflictPolicy::KeepBoth)
            && !matches!(a.kind, ActionKind::Delete)
            && occupied(&dst, &target)?
        {
            target = unique(&dst, &target, &builder.reserved)?;
        }
        let start = builder.records.len();
        builder.expand(a, &a.source, &target)?;
        if start != builder.records.len() {
            resolved.insert(a.id.clone(), target);
        }
    }
    let fingerprint = hash(&serde_json::to_vec(&(
        &normalized,
        &source,
        &destination,
        &builder.records,
        &builder.warnings,
    ))?)
    .sha256;
    let active: BTreeSet<_> = plan
        .actions
        .iter()
        .filter(|a| a.selected && a.kind != ActionKind::Skip)
        .map(|a| a.id.as_str())
        .collect();
    builder
        .records
        .retain(|r| active.contains(r.action_id.as_str()));
    builder.warnings.retain(|w|matches!(w,Warning::SymlinkSkipped{action_id,..} if active.contains(action_id.as_str())));
    resolved.retain(|id, _| active.contains(id.as_str()));
    Ok(Preview {
        source,
        destination,
        destination_id: id.clone(),
        records: builder.records,
        warnings: builder.warnings,
        resolved,
        fingerprint,
    })
}
