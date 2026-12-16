use super::*;
use cap_std::fs::OpenOptions;
use std::{fs, time::SystemTime};
use uuid::Uuid;

/// Closing one descriptor does not release a flock while another descriptor
/// references the same open file description (for example, during fork/exec).
pub(super) struct StoreLock(pub(super) fs::File);

impl Drop for StoreLock {
    fn drop(&mut self) {
        if let Err(error) = self.0.unlock() {
            tracing::warn!(%error, "failed to release snapshot store lock");
        }
    }
}

#[derive(Clone)]
pub struct Store {
    pub(super) path: PathBuf,
    pub(super) free: fn(&Path) -> io::Result<u64>,
    #[cfg(test)]
    pub(super) corrupt: Option<String>,
    #[cfg(test)]
    pub(super) crash_after_publish: bool,
}

impl Store {
    pub fn app_data() -> io::Result<Self> {
        let base =
            directories::BaseDirs::new().ok_or_else(|| bad("no application data directory"))?;
        Ok(Self::at(base.data_dir().join("carryover/snapshots")))
    }

    /// An explicit, trusted store root for isolated installations and tests.
    pub fn at(path: PathBuf) -> Self {
        Self {
            path,
            free: |path| fs2::available_space(path),
            #[cfg(test)]
            corrupt: None,
            #[cfg(test)]
            crash_after_publish: false,
        }
    }

    pub fn with_free_space(mut self, free: fn(&Path) -> io::Result<u64>) -> Self {
        self.free = free;
        self
    }

    pub(super) fn location(&self, source: &Path, destination: &Path) -> io::Result<PathBuf> {
        if !self.path.is_absolute()
            || self
                .path
                .components()
                .any(|p| p == std::path::Component::ParentDir)
        {
            return Err(bad("invalid snapshot root"));
        }
        let ancestor = self
            .path
            .ancestors()
            .find(|p| p.exists())
            .ok_or_else(|| bad("no snapshot volume"))?;
        let base = root(ancestor)?;
        let resolved = base.join(self.path.strip_prefix(ancestor).map_err(bad_path)?);
        separate(&resolved, source)?;
        separate(&resolved, destination)?;
        Ok(base)
    }

    pub(super) fn open(&self, create: bool) -> io::Result<(Dir, StoreLock)> {
        let dir = anchor(&root(&self.path)?)?;
        inspect(&dir, Path::new("store.lock"))?;
        let lock = dir
            .open_with(
                "store.lock",
                OpenOptions::new().read(true).write(true).create(create),
            )?
            .into_std();
        lock.try_lock().map_err(io::Error::from)?;
        let lock = StoreLock(lock);
        inventory(&dir)?;
        Ok((dir, lock))
    }

    pub(super) fn create(
        &self,
        preview: prepare::Preview,
    ) -> io::Result<(Manifest, Dir, StoreLock)> {
        self.location(&preview.source, &preview.destination)?;
        fs::create_dir_all(&self.path)?;
        self.location(&preview.source, &preview.destination)?;
        let (dir, lock) = self.open(true)?;
        let id = Uuid::new_v4().to_string();
        let manifest = Manifest {
            has_destination_summary: true,
            new_root: preview.new_root,
            id,
            created_at_unix_secs: SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .map_err(io::Error::other)?
                .as_secs(),
            fingerprint: preview.fingerprint,
            source_root: preview.source,
            destination_root: preview.destination,
            destination_id: preview.destination_id,
            records: preview.records,
            completed: vec![],
            failed: vec![],
            created_dirs: vec![],
        };
        // No fallible work after allocating the ID until the report guard is active.
        dir.create_dir(&manifest.id)?;
        Ok((manifest, dir, lock))
    }

    pub fn list(&self, instances: &[Instance]) -> Result<Vec<SnapshotInfo>, EngineError> {
        self.list_inner(instances).map_err(failure)
    }

    fn list_inner(&self, instances: &[Instance]) -> io::Result<Vec<SnapshotInfo>> {
        if !self.path.try_exists()? {
            return Ok(vec![]);
        }
        // Listing never creates the store or its lock.
        let dir = anchor(&root(&self.path)?)?;
        let mut summaries = vec![];
        for id in inventory(&dir)?.0 {
            let (manifest, snap) = match load(&dir, &id) {
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                other => other?,
            };
            let can_undo = manifest.destination(instances).is_ok_and(|dst| {
                manifest
                    .records
                    .iter()
                    .any(|r| r.state.needs_undo() && r.metadata_restorable(&dst, &snap).is_ok())
            });
            summaries.push(SnapshotInfo {
                destination_root: manifest.has_destination_summary.then(|| {
                    manifest.new_root.as_ref().map_or_else(
                        || manifest.destination_root.clone(),
                        |relative| manifest.destination_root.join(relative),
                    )
                }),
                created_new_instance: manifest.has_destination_summary
                    && manifest.new_root.is_some(),
                id,
                name: manifest.destination_id,
                created_at_unix_secs: manifest.created_at_unix_secs,
                completed_count: manifest.completed.len() as u64,
                failed_count: manifest.failed.len() as u64,
                backup_bytes: manifest
                    .records
                    .iter()
                    .filter_map(|r| r.before.as_ref())
                    .map(|h| h.bytes)
                    .fold(0, u64::saturating_add),
                written_bytes: manifest
                    .records
                    .iter()
                    .filter(|r| matches!(r.state, State::Applied | State::Undone))
                    .filter_map(|r| r.after.as_ref())
                    .map(|h| h.bytes)
                    .fold(0, u64::saturating_add),
                can_undo,
            });
        }
        summaries.sort_by_key(|s| std::cmp::Reverse(s.created_at_unix_secs));
        Ok(summaries)
    }
}

/// A reader can also see an in-progress backup before its first manifest.
pub(super) fn inventory(dir: &Dir) -> io::Result<(Vec<String>, usize)> {
    let mut ids = Vec::new();
    let mut interrupted_count = 0;
    for entry in dir.entries()? {
        let entry = entry?;
        let Some(id) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if !valid_id(&id) || !entry.file_type()?.is_dir() {
            continue;
        }
        let manifest = Path::new(&id).join("manifest.json");
        if inspect(dir, &manifest)?.is_none() {
            interrupted_count += 1;
        } else {
            ids.push(id);
        }
    }
    if interrupted_count > 0 {
        tracing::warn!(
            interrupted_count,
            "Snapshot directories without a manifest, possibly interrupted backups"
        );
    }
    Ok((ids, interrupted_count))
}

fn bad_path(e: std::path::StripPrefixError) -> io::Error {
    io::Error::other(e)
}

pub(super) fn valid_id(id: &str) -> bool {
    Uuid::parse_str(id).is_ok_and(|v| v.to_string() == id)
}

const JOURNAL_THRESHOLD: usize = 64;

#[derive(Serialize, Deserialize)]
pub(super) enum JournalEntry {
    State { index: usize, state: State },
    After { index: usize, after: DigestInfo },
    CreatedDir(PathBuf),
    CreatedDirs(Vec<PathBuf>),
    CompletedAdd(String),
    Failed(FailedAction),
}

pub(super) struct Journal(cap_std::fs::File);

impl Journal {
    pub(super) fn create(snap: &Dir) -> io::Result<Self> {
        let mut opts = cap_std::fs::OpenOptions::new();
        opts.create(true).write(true).truncate(true);
        let file = retry_io(Path::new("journal.log"), || {
            snap.open_with("journal.log", &opts)
        })?;
        Ok(Self(file))
    }

    pub(super) fn append(&mut self, entry: &JournalEntry) -> io::Result<()> {
        use std::io::Write;
        let mut line = serde_json::to_vec(entry)?;
        line.push(b'\n');
        self.0.write_all(&line)?;
        self.0.flush()
    }

    pub(super) fn compact(self, manifest: &Manifest, snap: &Dir) -> io::Result<()> {
        manifest.save(snap)?;
        drop(self);
        match retry_io(Path::new("journal.log"), || snap.remove_file("journal.log")) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e),
        }
    }
}

/// Switches from per-transition atomic manifest rewrites (small plans) to an
/// append-only journal (large plans) so multi-thousand-file runs stay O(N).
pub(super) enum Tracker {
    Inline,
    Log(Journal),
}

impl Tracker {
    pub(super) fn start(manifest: &Manifest, snap: &Dir) -> io::Result<Self> {
        if manifest.records.len() <= JOURNAL_THRESHOLD {
            Ok(Self::Inline)
        } else {
            Ok(Self::Log(Journal::create(snap)?))
        }
    }

    pub(super) fn record_state(
        &mut self,
        manifest: &Manifest,
        snap: &Dir,
        index: usize,
        state: State,
    ) -> io::Result<()> {
        match self {
            Self::Inline => manifest.save(snap),
            Self::Log(journal) => journal.append(&JournalEntry::State { index, state }),
        }
    }

    pub(super) fn download_pending(
        &mut self,
        manifest: &mut Manifest,
        snap: &Dir,
        index: usize,
        after: DigestInfo,
    ) -> io::Result<()> {
        manifest.records[index].after = Some(after.clone());
        manifest.records[index].state = State::Pending;
        match self {
            Self::Inline => manifest.save(snap),
            Self::Log(journal) => {
                journal.append(&JournalEntry::After { index, after })?;
                journal.append(&JournalEntry::State {
                    index,
                    state: State::Pending,
                })
            }
        }
    }

    pub(super) fn created_dir(
        &mut self,
        manifest: &Manifest,
        snap: &Dir,
        path: &Path,
        save_inline: bool,
    ) -> io::Result<()> {
        match self {
            Self::Inline => {
                if save_inline {
                    manifest.save(snap)?;
                }
                Ok(())
            }
            Self::Log(journal) => journal.append(&JournalEntry::CreatedDir(path.to_owned())),
        }
    }

    pub(super) fn completed_add(
        &mut self,
        manifest: &Manifest,
        snap: &Dir,
        id: &str,
    ) -> io::Result<()> {
        match self {
            Self::Inline => manifest.save(snap),
            Self::Log(journal) => journal.append(&JournalEntry::CompletedAdd(id.to_owned())),
        }
    }

    pub(super) fn failed_add(&mut self, failed: &FailedAction) -> io::Result<()> {
        if let Self::Log(journal) = self {
            journal.append(&JournalEntry::Failed(failed.clone()))?;
        }
        Ok(())
    }

    pub(super) fn finish_rollback(&mut self, manifest: &Manifest, snap: &Dir) -> io::Result<()> {
        match self {
            Self::Inline => manifest.save(snap),
            Self::Log(journal) => {
                journal.append(&JournalEntry::CreatedDirs(manifest.created_dirs.clone()))
            }
        }
    }

    pub(super) fn finish_execute(self, manifest: &Manifest, snap: &Dir) -> io::Result<()> {
        match self {
            Self::Inline => manifest.save(snap),
            Self::Log(journal) => journal.compact(manifest, snap),
        }
    }

    pub(super) fn finish_undo(
        self,
        manifest: &Manifest,
        snap: &Dir,
        restored_any: bool,
    ) -> io::Result<()> {
        match self {
            Self::Inline => {
                if restored_any {
                    manifest.save(snap)?;
                }
                Ok(())
            }
            Self::Log(journal) => journal.compact(manifest, snap),
        }
    }
}

pub(super) fn load(dir: &Dir, id: &str) -> io::Result<(Manifest, Dir)> {
    if !valid_id(id) {
        return Err(bad("invalid snapshot ID"));
    }
    inspect(dir, Path::new(id))?;
    let snap = dir.open_dir(id)?;
    inspect(&snap, Path::new("manifest.json"))?;
    let manifest_file = retry_io(Path::new("manifest.json"), || snap.open("manifest.json"))?;
    let mut json: serde_json::Value = serde_json::from_reader(manifest_file)?;
    // Read original Stage 1 manifests without guessing whether an untouched
    // planned file was published. Only new records can have pending intent.
    if let Some(records) = json.get_mut("records").and_then(|v| v.as_array_mut()) {
        for record in records {
            if record.get("state").is_none() {
                let state = match (record["applied"].as_bool(), record["undone"].as_bool()) {
                    (Some(false), Some(false)) => State::Planned,
                    (Some(true), Some(false)) => State::Applied,
                    (Some(true), Some(true)) => State::Undone,
                    _ => return Err(bad("invalid legacy record state")),
                };
                record["state"] = serde_json::to_value(state)?;
            }
        }
    }
    let mut manifest: Manifest = serde_json::from_value(json)?;
    if manifest.id != id {
        return Err(bad("snapshot ID mismatch"));
    }
    if inspect(&snap, Path::new("journal.log"))?.is_some() {
        let data = retry_io(Path::new("journal.log"), || snap.read("journal.log"))?;
        if let Some(end) = data.iter().rposition(|&b| b == b'\n') {
            for line in data[..=end]
                .split(|&b| b == b'\n')
                .filter(|l| !l.is_empty())
            {
                let entry: JournalEntry = serde_json::from_slice(line)?;
                manifest.apply_journal(entry)?;
            }
        }
    }
    if manifest.new_root.is_some() != (manifest.destination_id == NEW_PARENT) {
        return Err(bad("inconsistent instance scope"));
    }
    if let Some(root) = &manifest.new_root {
        relative(root)?;
        if root.components().count() > 1
            && !(root.components().count() == 2 && root.ends_with(".minecraft"))
        {
            return Err(bad("invalid instance root"));
        }

        if manifest.records.iter().any(|r| {
            !r.destination.starts_with(root)
                || r.destination == *root
                || !matches!(r.kind.as_str(), "download" | "copy")
        }) || manifest.created_dirs.iter().any(|dir| {
            !root.starts_with(dir)
                && !manifest
                    .records
                    .iter()
                    .any(|r| r.destination.starts_with(dir))
        }) {
            return Err(bad("manifest escapes new instance"));
        }
    }
    for (n, r) in manifest.records.iter().enumerate() {
        relative(&r.destination)?;
        if r.backup_file != r.before.as_ref().map(|_| PathBuf::from(format!("{n}.bak"))) {
            return Err(bad("invalid backup reference"));
        }
        if !r.directory && r.existed_before != r.before.is_some() {
            return Err(bad("invalid backup state"));
        }
    }
    for path in &manifest.created_dirs {
        relative(path)?;
    }
    Ok((manifest, snap))
}

impl Manifest {
    fn apply_journal(&mut self, entry: JournalEntry) -> io::Result<()> {
        match entry {
            JournalEntry::State { index, state } => {
                let r = self
                    .records
                    .get_mut(index)
                    .ok_or_else(|| bad("invalid journal record index"))?;
                r.state = state;
            }
            JournalEntry::After { index, after } => {
                let r = self
                    .records
                    .get_mut(index)
                    .ok_or_else(|| bad("invalid journal record index"))?;
                r.after = Some(after);
            }
            JournalEntry::CreatedDir(path) => self.created_dirs.push(path),
            JournalEntry::CreatedDirs(paths) => self.created_dirs = paths,
            JournalEntry::CompletedAdd(id) => self.completed.push(id),
            JournalEntry::Failed(f) => self.failed.push(f),
        }
        Ok(())
    }

    pub(super) fn destination(&self, instances: &[Instance]) -> io::Result<Dir> {
        let path = registered(instances, &self.destination_id)?;
        if path != self.destination_root {
            return Err(bad("registered root changed"));
        }
        if self.source_root != path {
            separate(&self.source_root, &path)?;
        } else if self.records.iter().any(|r| {
            !matches!(r.kind.as_str(), "download" | "delete")
                || r.destination.parent() != Some(Path::new("mods"))
        }) {
            return Err(bad("invalid in-place manifest"));
        }
        anchor(&path)
    }
    pub(super) fn save(&self, snap: &Dir) -> io::Result<()> {
        let path = Path::new("manifest.json");
        let data = serde_json::to_vec_pretty(self)?;
        publish(
            snap,
            path,
            &data[..],
            &hash(&data),
            digest(snap, path)?.as_ref(),
            |_| Ok(()),
            |_, _| Ok(()),
        )
    }
}

impl Store {
    pub fn delete(&self, id: &str, force: bool) -> Result<(), EngineError> {
        if !valid_id(id) {
            return Err(EngineError::UnknownSnapshot(id.into()));
        }
        let (dir, _lock) = self.open(false).map_err(failure)?;
        let meta = inspect(&dir, Path::new(id)).map_err(failure)?;
        if !meta.is_some_and(|m| m.is_dir()) {
            return Err(EngineError::UnknownSnapshot(id.into()));
        }
        if !force {
            let (m, _) = load(&dir, id).map_err(failure)?;
            if m.records.iter().any(|r| r.state.needs_undo()) {
                return Err(failure("snapshot has outstanding changes"));
            }
        }
        retry_io(Path::new(id), || dir.remove_dir_all(id)).map_err(failure)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    struct Noop;
    impl Events for Noop {
        fn emit(&self, _: Event) {}
        fn cancelled(&self) -> bool {
            false
        }
    }

    fn inst(id: &str, root: PathBuf) -> Instance {
        Instance {
            id: id.into(),
            name: id.into(),
            root,
            launcher: Launcher::Folder,
            loader: Loader::Fabric,
            version: McVersion {
                release: "1.21.4".into(),
                data_version: Some(4189),
            },
        }
    }

    #[test]
    fn list_checks_metadata_only_while_undo_verifies_hashes() {
        let root = tempdir().unwrap();
        let src = root.path().join("src");
        let dst = root.path().join("dst");
        let store_path = root.path().join("store");
        fs::create_dir_all(&src).unwrap();
        fs::create_dir_all(&dst).unwrap();
        fs::write(src.join("a"), b"hello").unwrap();
        let instances = [inst("src", src), inst("dst", dst.clone())];
        let mut plan = Plan {
            fingerprint: String::new(),
            request: PlanRequest {
                release_channel: Default::default(),
                from: "src".into(),
                to: Destination::Existing("dst".into()),
                include: vec![Category::ResourcePacks],
                conflict_policy: ConflictPolicy::Overwrite,
                target_version: None,
                mod_selection: None,
                server_remap: Default::default(),
            },
            actions: vec![Action {
                id: "a".into(),
                category: Category::ResourcePacks,
                kind: ActionKind::Copy,
                source: PathBuf::from("a"),
                destination: PathBuf::from("a"),
                size_bytes: 5,
                selected: true,
            }],
            warnings: vec![],
        };
        plan.fingerprint = fingerprint(&instances, &plan).unwrap();

        let store = Store::at(store_path);
        let report = store.execute(&instances, &plan, false, &Noop).unwrap();
        assert_eq!(report.completed, vec!["a"]);
        let snapshot_id = report.snapshot_id.as_deref().unwrap();

        // Same-length modification does not read or hash contents during list().
        fs::write(dst.join("a"), b"world").unwrap();
        let snaps = store.list(&instances).unwrap();
        assert_eq!(snaps.len(), 1);
        assert!(snaps[0].can_undo);

        // Undo rechecks SHA-256 and refuses to overwrite external edits.
        let undo_report = store.undo(&instances, snapshot_id, &Noop).unwrap();
        assert!(undo_report.completed.is_empty());
        assert_eq!(undo_report.failed.len(), 1);
        assert_eq!(undo_report.failed[0].kind, FailureKind::UndoConflict);
        assert_eq!(fs::read(dst.join("a")).unwrap(), b"world");

        // Changing byte length flips metadata can_undo to false.
        fs::write(dst.join("a"), b"longer!").unwrap();
        let snaps = store.list(&instances).unwrap();
        assert!(!snaps[0].can_undo);
    }

    #[test]
    fn journal_crash_recovery_replays_pending_records_above_threshold() {
        let root = tempdir().unwrap();
        let src = root.path().join("src");
        let dst = root.path().join("dst");
        let store_path = root.path().join("store");
        fs::create_dir_all(&src).unwrap();
        fs::create_dir_all(&dst).unwrap();

        let count = JOURNAL_THRESHOLD + 6;
        let mut actions = Vec::new();
        for i in 0..count {
            let name = format!("f_{i:03}.txt");
            fs::write(src.join(&name), format!("data-{i}")).unwrap();
            actions.push(Action {
                id: format!("act-{i:03}"),
                category: Category::Screenshots,
                kind: ActionKind::Copy,
                source: PathBuf::from(&name),
                destination: PathBuf::from(&name),
                size_bytes: format!("data-{i}").len() as u64,
                selected: true,
            });
        }
        let instances = [inst("src", src), inst("dst", dst.clone())];
        let mut plan = Plan {
            fingerprint: String::new(),
            request: PlanRequest {
                release_channel: Default::default(),
                from: "src".into(),
                to: Destination::Existing("dst".into()),
                include: vec![Category::Screenshots],
                conflict_policy: ConflictPolicy::Overwrite,
                target_version: None,
                mod_selection: None,
                server_remap: Default::default(),
            },
            actions,
            warnings: vec![],
        };
        plan.fingerprint = fingerprint(&instances, &plan).unwrap();

        let mut store = Store::at(store_path.clone());
        store.crash_after_publish = true;
        let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = store.execute(&instances, &plan, false, &Noop);
        }));
        assert!(panic.is_err());
        assert!(dst.join("f_000.txt").exists());

        let reopened = Store::at(store_path.clone());
        let snaps = reopened.list(&instances).unwrap();
        assert_eq!(snaps.len(), 1);
        assert!(snaps[0].can_undo);
        assert!(store_path.join(&snaps[0].id).join("journal.log").exists());

        let undo_report = reopened.undo(&instances, &snaps[0].id, &Noop).unwrap();
        assert_eq!(undo_report.completed, vec!["act-000"]);
        assert!(!dst.join("f_000.txt").exists());
        // Compaction on clean finish removes the temporary journal.
        assert!(!store_path.join(&snaps[0].id).join("journal.log").exists());
    }
}
