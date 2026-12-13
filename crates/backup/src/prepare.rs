use super::*;

pub const NEW_PARENT: &str = "carryover:authorized-new-instance-parent";
pub fn jar_path(name: &str) -> io::Result<PathBuf> {
    let p = Path::new(name);
    relative(p)?;
    if name.len() > 240
        || name.len() <= 4
        || name.contains(['/', '\\'])
        || name.contains("..")
        || !name.to_ascii_lowercase().ends_with(".jar")
    {
        return Err(bad("invalid mod archive name"));
    }
    Ok(Path::new("mods").join(name))
}
fn check_jar(p: &Path) -> io::Result<()> {
    let name = p
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or_else(|| bad("invalid jar"))?;
    if p != jar_path(name)? {
        return Err(bad("jar outside mods directory"));
    }
    Ok(())
}
pub(crate) struct Preview {
    pub new_root: Option<PathBuf>,
    pub source: PathBuf,
    pub destination: PathBuf,
    pub destination_id: String,
    pub records: Vec<Record>,
    pub warnings: Vec<Warning>,
    pub resolved: BTreeMap<String, PathBuf>,
    pub fingerprint: String,
}

struct DirCache<'a> {
    dir: &'a Dir,
    // Maps parent dir -> (folded key -> (first actual name, collides with alias)).
    entries: BTreeMap<PathBuf, BTreeMap<String, (std::ffi::OsString, bool)>>,
}

impl<'a> DirCache<'a> {
    fn new(dir: &'a Dir) -> Self {
        Self {
            dir,
            entries: BTreeMap::new(),
        }
    }

    fn occupied(&mut self, path: &Path) -> io::Result<bool> {
        let mut parent = PathBuf::new();
        for part in path.components() {
            let next = parent.join(part);
            if !self.entries.contains_key(&parent) {
                let iter = if parent.as_os_str().is_empty() {
                    self.dir.entries()?
                } else {
                    self.dir.read_dir(&parent)?
                };
                let mut map = BTreeMap::new();
                for item in iter {
                    let name = item?.file_name();
                    let k = key(Path::new(&name))?;
                    map.entry(k)
                        .and_modify(|(_, multiple)| *multiple = true)
                        .or_insert((name, false));
                }
                self.entries.insert(parent.clone(), map);
            }
            let part_key = key(Path::new(part.as_os_str()))?;
            let Some((existing, multiple)) = self.entries[&parent].get(&part_key) else {
                return Ok(false);
            };
            if *multiple || existing != part.as_os_str() {
                return Err(bad("destination aliases an existing name"));
            }
            inspect(self.dir, &next)?;
            parent = next;
        }
        Ok(true)
    }
}

fn unique(
    cache: &mut DirCache<'_>,
    path: &Path,
    reserved: &BTreeSet<String>,
) -> io::Result<PathBuf> {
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
        // Adding a suffix to a valid 255-byte component must not make it
        // unpublishable. Only shorten the new name, on a Unicode boundary.
        let suffix = format!(" ({i}){extension}");
        let limit = 255usize
            .checked_sub(suffix.len())
            .ok_or_else(|| bad("extension too long for KeepBoth"))?;
        let prefix = &stem[..stem.floor_char_boundary(limit)];
        if prefix.is_empty() {
            return Err(bad("no room for KeepBoth suffix"));
        }
        let next = path.with_file_name(format!("{prefix}{suffix}"));
        if !reserved.contains(&key(&next)?) && !cache.occupied(&next)? {
            return Ok(next);
        }
    }
    Err(bad("no available CopyAs name"))
}

struct Builder<'a> {
    source: &'a Dir,
    destination: &'a Dir,
    dst_cache: DirCache<'a>,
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
            ActionKind::Download { url, sha, .. } => {
                if sha.len() != 128
                    || !sha.bytes().all(|b| b.is_ascii_hexdigit())
                    || a.size_bytes > 256 * 1024 * 1024
                {
                    return Err(bad("invalid download metadata"));
                }
                (
                    "download",
                    Input::Download {
                        url: url.clone(),
                        sha: sha.clone(),
                        size: a.size_bytes,
                    },
                    false,
                )
            }
            ActionKind::Delete => ("delete", Input::None, false),
            ActionKind::Create => ("create", Input::None, true),
            ActionKind::WriteFile { content } => {
                ("write_file", Input::Bytes(content.clone()), false)
            }
            _ => return Err(bad("unsupported operation")),
        };
        let exists = self.dst_cache.occupied(dst)?;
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
            state: State::Planned,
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
    let mods = plan.request.include.contains(&Category::Mods);
    let (id, new_root) = match &plan.request.to {
        Destination::Existing(id) if id != NEW_PARENT => (id.as_str(), None),
        Destination::NewInstance { name, launcher, .. } if !plan.request.include.is_empty() => {
            relative(Path::new(name))?;
            if name.contains(['/', '\\']) || name.len() > 120 {
                return Err(bad("invalid instance name"));
            }
            let mut path = PathBuf::from(name);
            if *launcher == Launcher::Prism {
                path.push(".minecraft");
            }
            (NEW_PARENT, Some(path))
        }
        _ => return Err(bad("unsupported destination")),
    };
    if plan.request.from == NEW_PARENT {
        return Err(bad("invalid source"));
    }
    let source = registered(instances, &plan.request.from)?;
    let destination = registered(instances, id)?;
    let inplace = id == plan.request.from && plan.request.include == [Category::Mods];
    if !inplace {
        separate(&source, &destination)?;
    }
    let src = anchor(&source)?;
    let dst = anchor(&destination)?;
    let mut dst_cache = DirCache::new(&dst);
    if let Some(path) = &new_root {
        if dst_cache.occupied(
            path.ancestors()
                .find(|p| p.components().count() == 1)
                .ok_or_else(|| bad("invalid instance"))?,
        )? {
            return Err(bad("instance already exists"));
        }
    }
    let mut sources = vec![];
    let mut previous = None;
    let mut builder = Builder {
        source: &src,
        destination: &dst,
        dst_cache,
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
        let prior: Option<(String, PathBuf)> = previous.take();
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
        let mut retire = None;
        if new_root.is_some() && !matches!(a.kind, ActionKind::Copy | ActionKind::Download { .. }) {
            return Err(bad("unsupported new instance operation"));
        }
        if inplace || a.category == Category::Mods || matches!(a.kind, ActionKind::Download { .. })
        {
            if !mods || a.category != Category::Mods {
                return Err(bad("invalid mods request"));
            }
            check_jar(&a.destination)?;
            match &a.kind {
                ActionKind::Download { .. } => {
                    check_jar(&a.source)?;
                    sources.push(
                        digest(&src, &a.source)?.ok_or_else(|| bad("missing installed jar"))?,
                    );
                }
                ActionKind::Delete if new_root.is_none() => {
                    let Some((required, old)) = prior else {
                        return Err(bad("unpaired deletion"));
                    };
                    if (inplace && old != a.destination)
                        || required.strip_prefix("mod:").is_none()
                        || required.strip_prefix("mod:") != a.id.strip_prefix("retire:")
                    {
                        return Err(bad("unrelated deletion"));
                    }
                    retire = Some(required);
                }
                ActionKind::Copy if !inplace => {
                    check_jar(&a.source)?;
                    if !inspect(&src, &a.source)?.is_some_and(|m| m.is_file()) {
                        return Err(bad("expected jar"));
                    }
                }
                _ => return Err(bad("unsupported mod operation")),
            }
        }
        let mut target = new_root
            .as_ref()
            .map_or_else(|| a.destination.clone(), |p| p.join(&a.destination));
        if (matches!(a.kind, ActionKind::CopyAs)
            || (a.category != Category::Mods && builder.policy == ConflictPolicy::KeepBoth))
            && !matches!(a.kind, ActionKind::Delete)
            && builder.dst_cache.occupied(&target)?
        {
            target = unique(&mut builder.dst_cache, &target, &builder.reserved)?;
        }
        let start = builder.records.len();
        if let Some(required) = retire {
            // Retirement is separately selected and backed up. Its target is the
            // installed jar, not the conflicting incoming filename.
            builder.policy = ConflictPolicy::Overwrite;
            builder.expand(a, &a.source, &target)?;
            builder.policy = plan.request.conflict_policy;
            builder.records[start].input = Input::Retire(required);
        } else {
            builder.expand(a, &a.source, &target)?;
            if a.category == Category::Mods
                && matches!(a.kind, ActionKind::Download { .. } | ActionKind::Copy)
                && (!inplace || a.source != target)
            {
                previous = Some((a.id.clone(), a.source.clone()));
            }
        }
        if start != builder.records.len() {
            resolved.insert(
                a.id.clone(),
                new_root.as_ref().map_or(target.clone(), |p| {
                    target.strip_prefix(p).unwrap().to_owned()
                }),
            );
        }
    }
    let fingerprint = hash(&serde_json::to_vec(&(
        &normalized,
        &sources,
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
    let omitted_mod = plan.actions.iter().any(|a| {
        a.category == Category::Mods
            && !matches!(a.kind, ActionKind::Delete)
            && !active.contains(a.id.as_str())
    });
    let suppressed: BTreeSet<_> = plan
        .actions
        .iter()
        .filter(|a| mods && (a.category == Category::ModConfigs || a.source.starts_with("config")))
        .filter_map(|a| {
            let owner =
                a.id.strip_prefix("linked/")
                    .and_then(|s| s.split_once('/'))
                    .map(|(id, _)| id);
            owner
                .map_or(omitted_mod, |id| !active.contains(id))
                .then_some(a.id.as_str())
        })
        .collect();
    builder.records.retain(|r|active.contains(r.action_id.as_str()) && !suppressed.contains(r.action_id.as_str()) && !matches!(&r.input,Input::Retire(id) if !active.contains(id.as_str()) || !resolved.contains_key(id)));
    builder.warnings.retain(|w|matches!(w,Warning::SymlinkSkipped{action_id,..} if active.contains(action_id.as_str())));
    let kept_actions: BTreeSet<_> = builder
        .records
        .iter()
        .map(|r| r.action_id.as_str())
        .collect();
    resolved.retain(|id, _| kept_actions.contains(id.as_str()));
    Ok(Preview {
        new_root,
        source,
        destination,
        destination_id: id.to_owned(),
        records: builder.records,
        warnings: builder.warnings,
        resolved,
        fingerprint,
    })
}
