//! Reuse the isolated synthetic jar and fake CDN fixtures from Stage 2.
use super::*;
use Category::*;

fn put(root: &Path, path: &str, content: &[u8]) {
    let file = root.join(path);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(file, content).unwrap();
}

fn level() -> Vec<u8> {
    // Named root compound, Data.DataVersion=4000 and Data.Version.Name="new".
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    gz.write_all(b"\x0a\0\0\x0a\0\x04Data\x03\0\x0bDataVersion\0\0\x0f\xa0\x0a\0\x07Version\x08\0\x04Name\0\x03new\0\0\0").unwrap();
    gz.finish().unwrap()
}

fn image(root: &Path) -> BTreeMap<PathBuf, Option<Vec<u8>>> {
    let mut out = BTreeMap::new();
    let mut todo = vec![root.to_owned()];
    while let Some(dir) = todo.pop() {
        for item in fs::read_dir(dir).unwrap() {
            let path = item.unwrap().path();
            let relative = path.strip_prefix(root).unwrap().to_owned();
            if path.is_dir() {
                todo.push(path);
                out.insert(relative, None);
            } else {
                out.insert(relative, Some(fs::read(path).unwrap()));
            }
        }
    }
    out
}

fn request(f: &Fixture, include: Vec<Category>) -> PlanRequest {
    let mut r = f.request("target");
    r.target_version = Some(McVersion {
        release: "older".into(),
        data_version: Some(3500),
    });
    r.include = include;
    r
}

#[tokio::test]
async fn every_category_in_one_snapshot() {
    let f = Fixture::new("good", &["a", "missing"]);
    let src = f.path("source");
    let dst = f.path("target");
    let data = level();
    let cases = [
        (Worlds, "saves/大/level.dat", data.as_slice()),
        (Worlds, "saves/大/region/r.0.0.mca", b"region" as &[u8]),
        (Options, "options.txt", b"version:3900\r\nfov:1\r\n"),
        (Servers, "servers.dat", b"servers"),
        (ModConfigs, "config/a.toml", b"config"),
        (ResourcePacks, "resourcepacks/folder/pack.mcmeta", b"pack"),
        (ShaderPacks, "shaderpacks/s.zip", b"shader"),
        (ShaderPacks, "optionsshaders.txt", b"settings"),
        (Screenshots, "screenshots/test.png", b"image"),
    ];
    for (_, name, bytes) in cases {
        put(&src, name, bytes)
    }
    put(&src, "config/missing.json", b"excluded");
    put(&src, "saves/大/session.lock", b"lock");
    put(&dst, "options.txt", b"old");
    put(&dst, "saves/大/level.dat", b"previous");
    let before = image(&dst);
    let original = image(&src);
    let source = Instance {
        id: "source".into(),
        name: "s".into(),
        root: src.clone(),
        loader: Loader::Fabric,
        launcher: Launcher::Folder,
        version: version(),
    };
    let found = migrators::Migrator::detect(&migrators::worlds::Worlds, &source).unwrap();
    assert_eq!(
        (found.entries, found.files, found.bytes),
        (1, 2, data.len() as u64 + 6)
    );
    let req = request(
        &f,
        vec![
            Mods,
            Worlds,
            Options,
            Servers,
            ModConfigs,
            ResourcePacks,
            ShaderPacks,
            Screenshots,
        ],
    );
    let p = f.plan(req.clone()).await;
    assert!(!p.fingerprint.is_empty());
    assert_eq!(p, f.plan(req).await);
    assert_eq!(before, image(&dst));
    assert!(p.warnings.contains(&Warning::Downgrade {
        from: McVersion {
            release: "new".into(),
            data_version: Some(4000)
        },
        to: p.request.target_version.clone().unwrap()
    }));
    assert!(p
        .warnings
        .iter()
        .any(|w| matches!(w,Warning::Downgrade{from,..} if from.data_version==Some(3900))));
    assert!(p.warnings.contains(&Warning::ReviewCompatibility {
        category: ModConfigs,
        entry: Some("a.toml".into()),
    }));
    assert_eq!(
        p.actions
            .iter()
            .find(|a| a.category == Worlds)
            .unwrap()
            .size_bytes,
        found.bytes
    );
    for (cat, _, _) in cases {
        assert!(p.actions.iter().any(|a| a.category == cat && a.selected));
    }
    let r = f.run(p, false).await;
    assert!(r.failed.is_empty(), "{r:?}");
    assert!(
        matches!(f.events(EngineCommand::ListSnapshots).await.as_slice(),[Event::Snapshots(s),Event::Completed] if s.len()==1)
    );
    for (_, name, bytes) in cases {
        assert_eq!(fs::read(dst.join(name)).unwrap(), bytes)
    }
    assert_eq!(fs::read(dst.join("mods/a-next.jar")).unwrap(), DATA);
    assert!(!dst.join("config/missing.json").exists());
    assert!(!dst.join("saves/大/session.lock").exists());
    f.undo(r).await;
    assert_eq!(before, image(&dst));
    assert_eq!(original, image(&src));
}

#[tokio::test]
async fn unreadable_world_and_long_names_in_new_instance() {
    let f = Fixture::new("good", &[]);
    let name = format!("screenshots/{}.png", "x".repeat(230));
    put(&f.path("source"), &name, b"shot");
    put(&f.path("source"), "saves/old/level.dat", b"invalid");
    let mut req = request(&f, vec![Worlds, Screenshots]);
    req.to = Destination::NewInstance {
        name: "fresh".into(),
        version: version(),
        loader: Loader::Fabric,
        launcher: Launcher::Prism,
    };
    let p = f.plan(req).await;
    assert_eq!(
        p.warnings,
        [Warning::ReviewCompatibility {
            category: Worlds,
            entry: Some("old".into()),
        }]
    );
    assert!(!f.path("new/fresh").exists());
    let r = f.run(p, false).await;
    assert!(r.failed.is_empty(), "{r:?}");
    let dst = f.path("new/fresh/.minecraft");
    assert_eq!(fs::read(dst.join(name)).unwrap(), b"shot");
    assert_eq!(
        fs::read(dst.join("saves/old/level.dat")).unwrap(),
        b"invalid"
    );
    f.undo(r).await;
    assert!(!f.path("new/fresh").exists());
}

#[tokio::test]
async fn unticked_mod_and_mixed_conflict_policies() {
    let f = Fixture::new("good", &["a", "b"]);
    put(&f.path("source"), "config/a-client.json", b"config");
    put(&f.path("source"), "config/b-client.json", b"other");
    put(&f.path("source"), "servers.dat", b"new");
    put(&f.path("target"), "servers.dat", b"old");
    put(&f.path("target"), "mods/b-next.jar", b"previous");
    let mut req = request(&f, vec![Servers, Mods, ModConfigs]);
    req.conflict_policy = ConflictPolicy::KeepBoth;
    let mut p = f.plan(req).await;
    p.actions
        .iter_mut()
        .find(|a| a.id == "mod:a.jar")
        .unwrap()
        .selected = false;
    let r = f.run(p, false).await;
    assert!(r.failed.is_empty(), "{r:?}");
    assert!(!f.path("target/config/a-client.json").exists());
    assert!(f.path("target/config/b-client.json").is_file());
    assert_eq!(fs::read(f.path("target/servers (1).dat")).unwrap(), b"new");
    assert_eq!(fs::read(f.path("target/servers.dat")).unwrap(), b"old");
    assert_eq!(fs::read(f.path("target/mods/b-next.jar")).unwrap(), DATA);
    f.undo(r).await;
    let mut req = request(&f, vec![Servers]);
    req.conflict_policy = ConflictPolicy::Skip;
    let p = f.plan(req).await;
    assert_eq!(p.actions[0].kind, ActionKind::Skip);
    assert!(f.run(p, false).await.completed.is_empty());
    assert_eq!(fs::read(f.path("target/servers.dat")).unwrap(), b"old");
}

#[tokio::test]
async fn portable_collision_and_unsupported_categories_refused() {
    let f = Fixture::new("good", &[]);
    put(&f.path("source"), "screenshots/Pic.png", b"a");
    put(&f.path("target"), "screenshots/pic.png", b"b");
    for cat in [Screenshots, Xaero, Schematics, Litematica] {
        let result = f
            .events(EngineCommand::Plan(request(&f, vec![Servers, cat])))
            .await;
        assert!(matches!(result.as_slice(), [Event::Error(_)]), "{result:?}");
    }
    assert!(!f.path("store").exists());
}

#[tokio::test]
async fn busy_world_and_cancel_during_copy() {
    let f = Fixture::new("good", &[]);
    let src = f.path("source");
    put(&src, "saves/w/level.dat", &level());
    put(&src, "saves/w/region/test", &vec![9; 1024 * 1024]);
    put(&src, "saves/w/session.lock", b"busy");
    put(&src, "servers.dat", b"later");
    let p = f.plan(request(&f, vec![Worlds, Servers])).await;
    let lock = fs::File::open(src.join("saves/w/session.lock")).unwrap();
    lock.try_lock().unwrap();
    let cmd = EngineCommand::Execute {
        plan: p,
        continue_on_error: false,
    };
    assert!(matches!(
        f.events(cmd.clone()).await.as_slice(),
        [
            Event::Started { .. },
            Event::Warning(Warning::GameRunning),
            Event::Error(_)
        ]
    ));
    drop(lock);
    let mut rx = f.engine.submit(cmd);
    let Some(Event::Started {
        operation_id,
        total_bytes,
        ..
    }) = rx.recv().await
    else {
        panic!()
    };
    assert_eq!(total_bytes, 1024 * 1024 + level().len() as u64 + 5);
    while !matches!(rx.recv().await.unwrap(),Event::Progress{unit:ProgressUnit::Bytes,bytes_done,..} if bytes_done>65536)
    {
    }
    assert_eq!(
        f.events(EngineCommand::Cancel { operation_id }).await,
        [Event::Completed]
    );
    let mut rest = vec![];
    while let Some(e) = rx.recv().await {
        rest.push(e)
    }
    let [.., Event::Report(r), Event::Error(_)] = rest.as_slice() else {
        panic!("{rest:?}")
    };
    assert_eq!(r.completed.len(), 1);
    assert!(!f.path("target/servers.dat").exists());
    assert_eq!(
        fs::metadata(f.path("target/saves/w/region/test"))
            .unwrap()
            .len(),
        1024 * 1024
    );
    f.undo(r.clone()).await;
    assert!(image(&f.path("target")).len() == 1);
}

#[tokio::test]
async fn world_payload_is_charged_before_backup() {
    let mut f = Fixture::new("good", &[]);
    put(&f.path("source"), "saves/w/level.dat", &level());
    put(
        &f.path("source"),
        "saves/w/region/r",
        &vec![7; 2 * 1024 * 1024],
    );
    let store = backup::Store::at(f.path("store")).with_free_space(|_| Ok(2 * 1024 * 1024));
    f.engine = f.engine.with_snapshot_store(store);
    let p = f.plan(request(&f, vec![Worlds])).await;
    let events = f
        .events(EngineCommand::Execute {
            plan: p,
            continue_on_error: false,
        })
        .await;
    assert!(
        matches!(events.as_slice(),[Event::Started{total_bytes,..},Event::Error(EngineError::Failed(reason))] if *total_bytes>2*1024*1024 && reason.contains("insufficient space"))
    );
    assert!(!f.path("store").exists());
    assert!(!f.path("target/saves").exists());
}

#[tokio::test]
async fn keep_both_at_component_limit_preserves_original() {
    let f = Fixture::new("good", &[]);
    let name = format!("screenshots/{}.png", "x".repeat(251));
    put(&f.path("source"), &name, b"incoming");
    put(&f.path("target"), &name, b"existing");
    let mut req = request(&f, vec![Screenshots]);
    req.conflict_policy = ConflictPolicy::KeepBoth;
    let p = f.plan(req).await;
    let report = f.run(p, false).await;
    assert!(report.failed.is_empty(), "{report:?}");
    let copy = f
        .path("target")
        .join(&report.resolved_destinations[&report.completed[0]]);
    assert_eq!(fs::read(&copy).unwrap(), b"incoming");
    f.undo(report).await;
    assert!(!copy.exists());
    assert_eq!(fs::read(f.path("target").join(name)).unwrap(), b"existing");
}

#[tokio::test]
async fn failed_download_does_not_publish_linked_configs() {
    let f = Fixture::new("bad hash", &["a"]);
    put(&f.path("source"), "config/a.toml", b"updated");
    put(&f.path("target"), "config/a.toml", b"original");
    let p = f.plan(request(&f, vec![Mods, ModConfigs])).await;
    let r = f.run(p, true).await;
    assert_eq!(r.failed.len(), 2);
    assert_eq!(
        fs::read(f.path("target/config/a.toml")).unwrap(),
        b"original"
    );
}
