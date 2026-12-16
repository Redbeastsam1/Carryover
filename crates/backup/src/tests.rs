use super::*;
use std::{cell::RefCell, fs};
use tempfile::TempDir;

struct Fixture {
    _tmp: TempDir,
    roots: Vec<Instance>,
    store: Store,
    events: RefCell<Vec<Event>>,
}
impl Events for Fixture {
    fn emit(&self, e: Event) {
        self.events.borrow_mut().push(e)
    }
    fn cancelled(&self) -> bool {
        false
    }
}
impl Fixture {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let roots = ["source", "destination"]
            .into_iter()
            .map(|id| {
                let root = tmp.path().join(id);
                fs::create_dir(&root).unwrap();
                Instance {
                    id: id.into(),
                    name: id.into(),
                    root,
                    launcher: Launcher::Folder,
                    loader: Loader::Unknown,
                    version: McVersion {
                        release: "unknown".into(),
                        data_version: None,
                    },
                }
            })
            .collect();
        let store = Store::at(tmp.path().join("data/snapshots"));
        Self {
            _tmp: tmp,
            roots,
            store,
            events: RefCell::default(),
        }
    }
    fn src(&self) -> &Path {
        &self.roots[0].root
    }
    fn dst(&self) -> &Path {
        &self.roots[1].root
    }
    fn plan(&self, actions: Vec<Action>) -> Plan {
        let mut plan = request(actions);
        plan.fingerprint = fingerprint(&self.roots, &plan).unwrap();
        plan
    }
    fn execute(&self, plan: &Plan) -> Result<Report, EngineError> {
        self.store.execute(&self.roots, plan, false, self)
    }
    fn undo(&self, id: &str) -> Report {
        self.store.undo(&self.roots, id, self).unwrap()
    }
}

fn request(actions: Vec<Action>) -> Plan {
    Plan {
        request: PlanRequest {
            release_channel: Default::default(),
            from: "source".into(),
            to: Destination::Existing("destination".into()),
            target_version: None,
            include: vec![Category::Worlds],
            conflict_policy: ConflictPolicy::Overwrite,
            mod_selection: None,
            server_remap: Default::default(),
        },
        actions,
        warnings: vec![],
        fingerprint: String::new(),
    }
}
fn action(name: &str, kind: ActionKind) -> Action {
    Action {
        id: name.into(),
        kind,
        source: name.into(),
        destination: name.into(),
        size_bytes: 0,
        category: Category::Worlds,
        selected: true,
    }
}
fn copy(name: &str) -> Action {
    action(name, ActionKind::Copy)
}
fn write(path: &Path, bytes: &[u8]) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
}
type Tree = BTreeMap<PathBuf, Option<Vec<u8>>>;
fn tree(root: &Path) -> Tree {
    fn visit(root: &Path, path: &Path, map: &mut Tree) {
        for entry in fs::read_dir(path).unwrap() {
            let p = entry.unwrap().path();
            let name = p.strip_prefix(root).unwrap().to_owned();
            if p.is_dir() {
                map.insert(name, None);
                visit(root, &p, map)
            } else {
                map.insert(name, Some(fs::read(&p).unwrap()));
            }
        }
    }
    let mut map = Tree::new();
    visit(root, root, &mut map);
    map
}

#[test]
fn backup_overwrite_delete_and_repeat_undo() {
    let f = Fixture::new();
    write(&f.src().join("new"), b"new");
    write(&f.src().join("old"), b"replacement");
    write(&f.dst().join("old"), b"original");
    write(&f.dst().join("obsolete"), b"gone");
    let source = tree(f.src());
    let before = tree(f.dst());
    let p = f.plan(vec![
        copy("new"),
        action("old", ActionKind::Overwrite),
        action("obsolete", ActionKind::Delete),
    ]);
    let result = f.execute(&p).unwrap();
    assert_eq!(result.completed, ["new", "old", "obsolete"]);
    assert!(result.failed.is_empty());
    let id = result.snapshot_id.unwrap();
    let snapshot = f.store.path.join(&id);
    assert_eq!(fs::read(snapshot.join("1.bak")).unwrap(), b"original");
    assert_eq!(fs::read(snapshot.join("2.bak")).unwrap(), b"gone");
    assert_eq!(fs::read(f.dst().join("old")).unwrap(), b"replacement");
    assert!(!f.dst().join("obsolete").exists());
    let summary = &f.store.list(&f.roots).unwrap()[0];
    assert_eq!(
        (
            summary.completed_count,
            summary.backup_bytes,
            summary.written_bytes
        ),
        (3, 12, 14)
    );
    assert!(summary.can_undo);
    assert_eq!(f.undo(&id).completed.len(), 3);
    assert_eq!(tree(f.dst()), before);
    assert_eq!(tree(f.src()), source);
    assert!(!f.store.list(&f.roots).unwrap()[0].can_undo);
    assert!(f.undo(&id).completed.is_empty());
    assert_eq!(tree(f.dst()), before);
    assert!(snapshot.join("1.bak").exists());
    let next = f.execute(&p).unwrap().snapshot_id.unwrap();
    assert_ne!(id, next);
}

#[test]
fn changed_files_and_corrupt_backups_are_conflicts() {
    let f = Fixture::new();
    for name in ["a", "b", "c"] {
        write(&f.src().join(name), b"new");
    }
    for name in ["b", "c", "deleted"] {
        write(&f.dst().join(name), b"old");
    }
    let p = f.plan(vec![
        copy("a"),
        copy("b"),
        copy("c"),
        action("deleted", ActionKind::Delete),
    ]);
    let id = f.execute(&p).unwrap().snapshot_id.unwrap();
    for name in ["a", "b", "deleted"] {
        write(&f.dst().join(name), b"edited");
    }
    write(&f.store.path.join(&id).join("2.bak"), b"corrupt");
    let before = tree(f.dst());
    let report = f.undo(&id);
    assert_eq!(report.failed.len(), 4);
    assert!(report.completed.is_empty());
    assert_eq!(tree(f.dst()), before);
    assert!(!f.store.list(&f.roots).unwrap()[0].can_undo);
}

#[test]
fn reject_traversal_and_foreign_roots() {
    let f = Fixture::new();
    write(&f.src().join("ok"), b"data");
    for path in [
        "../outside",
        "x/../../a",
        "/absolute",
        "D:foo",
        "C:/foo",
        r"c:\tmp\a",
        r"\\server\share",
        r"\\?\C:\tmp",
        r"..\outside",
        "x:stream",
        "NUL.jar",
        "name.",
    ] {
        for source in [false, true] {
            let mut a = copy("ok");
            if source {
                a.source = path.into()
            } else {
                a.destination = path.into()
            }
            assert!(fingerprint(&f.roots, &request(vec![a])).is_err(), "{path}");
        }
    }
    let p = f.plan(vec![copy("ok")]);
    assert!(f.store.undo(&f.roots, "../oops", &f).is_err());
    assert!(Store::at(f.src().join("store"))
        .execute(&f.roots, &p, false, &f)
        .is_err());
    let mut roots = f.roots.clone();
    roots[1].root = f.src().into();
    assert!(fingerprint(&roots, &p).is_err());
    roots[1].root = f.src().join("sub");
    assert!(fingerprint(&roots, &p).is_err());
    fs::create_dir(&roots[1].root).unwrap();
    assert!(fingerprint(&roots, &p).is_err());
    fs::remove_dir(f.dst()).unwrap();
    assert!(f.execute(&p).is_err());
    assert!(!f.store.path.exists());
}

#[cfg(unix)]
#[test]
fn symlinks_escape_neither_root() {
    use std::os::unix::fs::symlink;
    let f = Fixture::new();
    let other = f._tmp.path().join("outside");
    write(&other.join("file"), b"untouched");
    write(&f.src().join("dir/file"), b"data");
    symlink(&other, f.src().join("dir/link")).unwrap();
    symlink(&other, f.dst().join("link")).unwrap();
    let mut a = copy("dir/link/file");
    a.destination = "ok".into();
    assert!(fingerprint(&f.roots, &request(vec![a])).is_err());
    let mut a = copy("dir/file");
    a.destination = "link/file".into();
    assert!(fingerprint(&f.roots, &request(vec![a])).is_err());
    let p = f.plan(vec![copy("dir")]);
    let report = f.execute(&p).unwrap();
    assert!(report.failed.is_empty());
    assert!(!f.dst().join("dir/link").exists());
    assert!(f.events.borrow().iter().any(|e|matches!(e,Event::Warning(Warning::SymlinkSkipped{relative_path,..}) if relative_path==Path::new("dir/link"))));
    assert_eq!(fs::read(other.join("file")).unwrap(), b"untouched");
}

#[test]
fn selection_skip_and_staleness() {
    let f = Fixture::new();
    for name in ["a", "b", "c"] {
        write(&f.src().join(name), b"original")
    }
    let mut p = f.plan(vec![copy("a"), copy("b"), action("c", ActionKind::Skip)]);
    p.actions[1].selected = false;
    let result = f.execute(&p).unwrap();
    assert_eq!(result.completed, ["a"]);
    assert_eq!(tree(f.dst()).len(), 1);
    assert_eq!(f.execute(&p), Err(EngineError::InvalidPlan));
    let mut p = f.plan(vec![copy("b")]);
    p.fingerprint.push('0');
    assert_eq!(f.execute(&p), Err(EngineError::InvalidPlan));
    p.fingerprint.pop();
    write(&f.src().join("b"), b"modified");
    assert_eq!(f.execute(&p), Err(EngineError::InvalidPlan));
    assert_eq!(f.store.list(&f.roots).unwrap().len(), 1);
}

#[test]
fn free_space_margin_and_busy_world() {
    let f = Fixture::new();
    write(&f.src().join("one"), b"tiny");
    let p = f.plan(vec![copy("one")]);
    for free in [0, 1024 * 1024] {
        let mut store = f.store.clone();
        store = store.with_free_space(if free == 0 {
            |_| Ok(0)
        } else {
            |_| Ok(1024 * 1024)
        });
        assert!(store.execute(&f.roots, &p, false, &f).is_err());
    }
    for dir in [f.src(), f.dst()] {
        let path = dir.join("saves/Busy/session.lock");
        write(&path, b"lock");
        let lock = fs::File::open(&path).unwrap();
        lock.try_lock().unwrap();
        assert!(f.execute(&p).is_err());
        assert!(matches!(
            f.events.borrow_mut().pop(),
            Some(Event::Warning(Warning::GameRunning))
        ));
        assert_eq!(fs::metadata(&path).unwrap().len(), 4);
    }
    assert!(!f.store.path.exists());
    assert!(!f.dst().join("one").exists());
}

#[test]
fn backup_failure_never_executes() {
    let f = Fixture::new();
    write(&f.src().join("a"), b"new");
    write(&f.dst().join("a"), b"old");
    let p = f.plan(vec![copy("a")]);
    // Occupy the store lock to force failure inside backup.
    fs::create_dir_all(&f.store.path).unwrap();
    let lock = fs::File::create(f.store.path.join("store.lock")).unwrap();
    lock.try_lock().unwrap();
    assert!(f.execute(&p).is_err());
    assert_eq!(f.events.borrow().as_slice(), [Event::Stage(Stage::Backup)]);
    assert_eq!(fs::read(f.dst().join("a")).unwrap(), b"old");
}

#[test]
fn corruption_and_continue_policy() {
    for keep in [false, true] {
        let mut f = Fixture::new();
        f.store.corrupt = Some("a".into());
        write(&f.src().join("a"), b"new");
        write(&f.src().join("b"), b"other");
        write(&f.dst().join("a"), b"old");
        let p = f.plan(vec![copy("a"), copy("b")]);
        let report = f.store.execute(&f.roots, &p, keep, &f).unwrap();
        assert_eq!(report.failed.len(), 1);
        assert!(report.failed[0].reason.contains("verification"));
        assert_eq!(report.completed.len(), usize::from(keep));
        assert_eq!(fs::read(f.dst().join("a")).unwrap(), b"old");
        assert_eq!(f.dst().join("b").exists(), keep);
        assert_eq!(tree(f.dst()).len(), 1 + usize::from(keep));
    }
}

#[test]
fn copy_as_and_conflict_policy() {
    let f = Fixture::new();
    write(&f.src().join("one.txt"), b"new");
    write(&f.dst().join("one.txt"), b"old");
    write(&f.dst().join("one (1).txt"), b"older");
    for (kind, policy) in [
        (ActionKind::CopyAs, ConflictPolicy::Overwrite),
        (ActionKind::Copy, ConflictPolicy::KeepBoth),
        (ActionKind::Copy, ConflictPolicy::Skip),
    ] {
        let mut p = request(vec![action("one.txt", kind)]);
        p.request.conflict_policy = policy;
        p.fingerprint = fingerprint(&f.roots, &p).unwrap();
        let result = f.execute(&p).unwrap();
        if policy == ConflictPolicy::Skip {
            assert!(result.completed.is_empty())
        } else {
            assert_eq!(
                result.resolved_destinations["one.txt"],
                Path::new("one (2).txt")
            );
            assert_eq!(fs::read(f.dst().join("one (2).txt")).unwrap(), b"new");
            f.undo(result.snapshot_id.as_ref().unwrap());
        }
        assert_eq!(fs::read(f.dst().join("one.txt")).unwrap(), b"old");
        assert_eq!(fs::read(f.dst().join("one (1).txt")).unwrap(), b"older");
    }
}

#[test]
fn portable_collisions_and_long_unicode_paths() {
    let f = Fixture::new();
    for (left, right) in [
        ("file", "FILE"),
        ("é", "e\u{301}"),
        ("Straße", "STRASSE"),
        ("Dir/one", "dir/two"),
    ] {
        let mut a = action("one", ActionKind::Create);
        a.destination = left.into();
        let mut b = action("two", ActionKind::Create);
        b.destination = right.into();
        assert!(fingerprint(&f.roots, &request(vec![a, b])).is_err());
    }
    let long = format!("{}🌍.txt", "世界-test-directory/".repeat(22));
    write(&f.src().join(&long), b"hello");
    let p = f.plan(vec![copy(&long)]);
    let result = f.execute(&p).unwrap();
    assert_eq!(fs::read(f.dst().join(&long)).unwrap(), b"hello");
    f.undo(&result.snapshot_id.unwrap());
    assert!(tree(f.dst()).is_empty());
}

#[test]
fn generated_tree_roundtrips() {
    let mut seed = 37u64;
    for _ in 0..16 {
        let f = Fixture::new();
        fs::create_dir_all(f.src().join("tree/empty")).unwrap();
        for index in 0..10 {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
            let name = format!("tree/{}/子/{index}", seed % 4);
            if seed & 2 != 0 {
                write(&f.src().join(&name), &seed.to_le_bytes())
            }
            if seed & 4 != 0 {
                write(&f.dst().join(&name), &seed.to_be_bytes())
            }
        }
        let src = tree(f.src());
        let dst = tree(f.dst());
        let result = f.execute(&f.plan(vec![copy("tree")])).unwrap();
        assert!(result.failed.is_empty());
        assert_eq!(tree(f.src()), src);
        let undone = f.undo(&result.snapshot_id.unwrap());
        assert!(undone.failed.is_empty());
        assert_eq!(tree(f.dst()), dst);
    }
}

#[test]
fn world_copy_leaves_session_locks_local() {
    let f = Fixture::new();
    let world = "saves/world";
    for root in [f.src(), f.dst()] {
        write(&root.join(world).join("session.lock"), b"local");
    }
    write(&f.src().join(world).join("level.dat"), b"world");
    let before = tree(f.dst());
    let p = f.plan(vec![copy(world)]);
    let report = f.execute(&p).unwrap();
    assert_eq!(report.completed, [world]);
    assert_eq!(f.store.list(&f.roots).unwrap()[0].backup_bytes, 0);
    f.undo(&report.snapshot_id.unwrap());
    assert_eq!(tree(f.dst()), before);
}

struct OnStage<F>(F);
impl<F: Fn(Stage)> Events for OnStage<F> {
    fn emit(&self, event: Event) {
        if let Event::Stage(stage) = event {
            (self.0)(stage);
        }
    }
    fn cancelled(&self) -> bool {
        false
    }
}

#[test]
fn changed_second_preimage_aborts_entire_backup() {
    let f = Fixture::new();
    for name in ["a", "b"] {
        write(&f.src().join(name), b"new");
        write(&f.dst().join(name), b"old");
    }
    let p = f.plan(vec![copy("a"), copy("b")]);
    let sink = OnStage(|stage| {
        assert_eq!(stage, Stage::Backup);
        write(&f.dst().join("b"), b"external edit");
    });
    assert!(f.store.execute(&f.roots, &p, true, &sink).is_err());
    assert_eq!(fs::read(f.dst().join("a")).unwrap(), b"old");
    assert_eq!(fs::read(f.dst().join("b")).unwrap(), b"external edit");
}

#[test]
fn final_verification_reports_all_external_changes() {
    let f = Fixture::new();
    let p = f.plan(
        ["a", "b"]
            .map(|name| action(name, ActionKind::WriteFile { content: vec![1] }))
            .into(),
    );
    let sink = OnStage(|stage| {
        if stage == Stage::Verify {
            for name in ["a", "b"] {
                write(&f.dst().join(name), b"external edit");
            }
        }
    });
    let result = f.store.execute(&f.roots, &p, true, &sink).unwrap();
    assert!(result.completed.is_empty());
    assert_eq!(result.failed.len(), 2);
    let before = tree(f.dst());
    assert_eq!(f.undo(&result.snapshot_id.unwrap()).failed.len(), 2);
    assert_eq!(tree(f.dst()), before);
}

#[test]
fn undo_rejects_manifest_escape_and_invalid_id() {
    let f = Fixture::new();
    write(&f.src().join("a"), b"file");
    let id = f
        .execute(&f.plan(vec![copy("a")]))
        .unwrap()
        .snapshot_id
        .unwrap();
    let path = f.store.path.join(&id).join("manifest.json");
    let mut json: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    json["records"][0]["destination"] = "../source/a".into();
    fs::write(path, serde_json::to_vec(&json).unwrap()).unwrap();
    for invalid in ["../source", &id] {
        assert!(f.store.undo(&f.roots, invalid, &f).is_err());
    }
    assert_eq!(tree(f.src()), tree(f.dst()));
    assert!(f.src().join("a").exists());
}

#[test]
fn crash_between_publish_and_mark_recovers_matching_files_only() {
    for (kind, existing) in [
        (ActionKind::Copy, false),
        (ActionKind::Overwrite, true),
        (ActionKind::Delete, true),
    ] {
        for conflict in [false, true] {
            let mut f = Fixture::new();
            write(&f.src().join("a"), b"new");
            let target = f.dst().join("a");
            if existing {
                write(&target, b"old");
            }
            let before = tree(f.dst());
            let p = f.plan(vec![action("a", kind.clone())]);
            f.store.crash_after_publish = true;
            let crash = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f.execute(&p)));
            assert!(crash.is_err());
            // Reopen using only disk state.
            let store = Store::at(f.store.path.clone());
            let rows = store.list(&f.roots).unwrap();
            assert!(rows[0].can_undo);
            let id = &rows[0].id;
            let path = store.path.join(id).join("manifest.json");
            let state = || {
                serde_json::from_slice::<serde_json::Value>(&fs::read(&path).unwrap()).unwrap()
                    ["records"][0]["state"]
                    .clone()
            };
            assert_eq!(state(), "pending");
            if conflict {
                write(&target, b"user edit");
            }
            let report = store.undo(&f.roots, id, &f).unwrap();
            if conflict {
                assert_eq!(report.failed[0].action_id, "a");
                assert_eq!(fs::read(target).unwrap(), b"user edit");
                assert_eq!(state(), "pending");
            } else {
                assert_eq!(report.completed, ["a"]);
                assert_eq!(tree(f.dst()), before);
                assert_eq!(state(), "undone");
                assert!(store.undo(&f.roots, id, &f).unwrap().completed.is_empty());
            }
        }
    }
}

#[test]
fn original_boolean_manifest_is_still_undoable() {
    let f = Fixture::new();
    write(&f.src().join("a"), b"new");
    let id = f
        .execute(&f.plan(vec![copy("a")]))
        .unwrap()
        .snapshot_id
        .unwrap();
    let path = f.store.path.join(&id).join("manifest.json");
    let mut json: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let r = &mut json["records"][0];
    assert_eq!(
        r.as_object_mut().unwrap().remove("state").unwrap(),
        "applied"
    );
    r["applied"] = true.into();
    r["undone"] = false.into();
    fs::write(path, serde_json::to_vec(&json).unwrap()).unwrap();
    assert_eq!(f.undo(&id).completed, ["a"]);
    assert!(!f.dst().join("a").exists());
}

#[test]
fn count_interrupted_snapshots_and_preserve_contents() {
    let f = Fixture::new();
    for _ in 0..2 {
        write(
            &f.store
                .path
                .join(uuid::Uuid::new_v4().to_string())
                .join("0.bak"),
            b"kept",
        );
    }
    write(&f.store.path.join("unrelated/0.bak"), b"ignore");
    let before = tree(&f.store.path);
    assert!(f.store.list(&f.roots).unwrap().is_empty());
    assert_eq!(tree(&f.store.path), before);
    let report = f
        .execute(&f.plan(vec![action("new", ActionKind::Create)]))
        .unwrap();
    let (ids, count) = store::inventory(&anchor(&f.store.path).unwrap()).unwrap();
    assert_eq!(ids, [report.snapshot_id.unwrap()]);
    assert_eq!(count, 2);
    let after = tree(&f.store.path);
    for (path, content) in before {
        assert_eq!(after[&path], content);
    }
}

#[test]
fn fresh_publication_is_private_and_leaves_one_name() {
    let f = Fixture::new();
    write(&f.src().join("a"), b"input");
    let result = f.execute(&f.plan(vec![copy("a")])).unwrap();
    assert_eq!(result.completed, ["a"]);
    assert_eq!(tree(f.dst()).len(), 1);
    assert_eq!(fs::read(f.dst().join("a")).unwrap(), b"input");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(f.dst().join("a"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o077, 0);
    }
}

#[cfg(windows)]
#[test]
fn windows_directory_links_and_separator_aliases() {
    let f = Fixture::new();
    assert_eq!(
        key(Path::new("one/two")).unwrap(),
        key(Path::new(r"one\two")).unwrap()
    );
    let link = f.dst().join("junction");
    match std::os::windows::fs::symlink_dir(f.src(), &link) {
        Ok(()) => {}
        Err(e) if e.raw_os_error() == Some(1314) => return, // no symlink privilege
        Err(e) => panic!("{e}"),
    }
    assert!(root(&link).is_err());
    assert!(inspect(&anchor(f.dst()).unwrap(), Path::new("junction/file")).is_err());
}

#[cfg(unix)]
#[test]
fn java_style_lock_blocks_a_second_process() {
    const PROBE: &str = "CARRYOVER_TEST_POSIX_LOCK";
    if let Some(path) = std::env::var_os(PROBE) {
        let file = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(path)
            .unwrap();
        let error =
            rustix::fs::fcntl_lock(&file, rustix::fs::FlockOperation::NonBlockingLockExclusive)
                .unwrap_err();
        assert!(error == rustix::io::Errno::ACCESS || error == rustix::io::Errno::AGAIN);
        return;
    }
    let f = Fixture::new();
    let path = f.dst().join("session.lock");
    write(&path, b"lock");
    let _guard = locks(&anchor(f.dst()).unwrap()).unwrap();
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "tests::java_style_lock_blocks_a_second_process"])
        .env(PROBE, path)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert!(String::from_utf8(output.stdout)
        .unwrap()
        .contains("1 passed"));
}

#[cfg(unix)]
#[test]
fn store_releases_lock_even_if_a_descriptor_survives() {
    let f = Fixture::new();
    fs::create_dir_all(&f.store.path).unwrap();
    let (_, guard) = f.store.open(true).unwrap();
    // Like a descriptor inherited between fork and exec, this shares the
    // open file description but must not extend the operation's critical section.
    let _inherited = guard.0.try_clone().unwrap();
    assert!(f.store.open(false).is_err());
    drop(guard);
    let _next = f.store.open(false).unwrap();
}
