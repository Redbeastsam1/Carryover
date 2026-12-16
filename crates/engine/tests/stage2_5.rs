#[path = "support/realistic.rs"]
mod realistic;

use carryover_types::*;
use engine::{Engine, RealEngine};
use realistic::{
    snapshot_canary, snapshot_tree, CurrentModrinthHttp, RealisticPrismFixture, TreeEntry,
};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::PathBuf;

fn instance(id: &str, root: PathBuf, launcher: Launcher) -> Instance {
    Instance {
        id: id.into(),
        name: id.into(),
        root,
        launcher,
        loader: Loader::Fabric,
        version: McVersion {
            release: "1.21.4".into(),
            data_version: Some(4189),
        },
    }
}

async fn collect_events<H: providers::Http>(
    engine: &RealEngine<H>,
    cmd: EngineCommand,
) -> Vec<Event> {
    let mut rx = engine.submit(cmd);
    let mut out = Vec::new();
    while let Some(ev) = rx.recv().await {
        out.push(ev);
    }
    out
}

fn take_plan(events: &[Event]) -> Plan {
    events
        .iter()
        .find_map(|e| match e {
            Event::PlanReady(p) => Some(p.clone()),
            _ => None,
        })
        .expect("PlanReady")
}

fn take_report(events: &[Event]) -> Report {
    events
        .iter()
        .find_map(|e| match e {
            Event::Report(r) => Some(r.clone()),
            _ => None,
        })
        .expect("Report")
}

fn expected_base_tree(include_corrupt_and_unmatched: bool) -> BTreeMap<PathBuf, TreeEntry> {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("expected");
    let prism = RealisticPrismFixture::populate(&dir, false);
    let game = &prism.game_root;

    // Destination does not receive session.lock or non-migrated Phase 2 dirs from RealEngine.
    fs::remove_file(game.join("saves/Survival (Overworld)/session.lock")).unwrap();
    fs::remove_dir_all(game.join("xaero")).unwrap();
    fs::remove_dir_all(game.join("XaeroWaypoints")).unwrap();
    fs::remove_dir_all(game.join("config/litematica")).unwrap();
    fs::remove_file(game.join("config/litematica.json")).unwrap();
    fs::remove_file(game.join("config/malilib.json")).unwrap();
    fs::remove_dir_all(game.join("schematics")).unwrap();
    if include_corrupt_and_unmatched {
        // When Mods includes a corrupt/skipped mod, RealEngine skips unmatched configs.
        fs::remove_file(game.join("config/custom_misc.toml")).unwrap();
        fs::remove_dir_all(game.join("config/foo")).unwrap();
    }
    snapshot_tree(game)
}

#[tokio::test]
async fn realistic_tree_roundtrips_all_enabled_categories_including_corrupt_and_newline_mods() {
    let tmp = tempfile::tempdir().unwrap();
    let src_dir = tmp.path().join("src_prism");
    let dst_dir = tmp.path().join("dst");
    let store_dir = tmp.path().join("store");
    let cache = tmp.path().join("versions.json");
    fs::create_dir_all(&dst_dir).unwrap();

    let src = RealisticPrismFixture::populate(&src_dir, true);
    let http = CurrentModrinthHttp {
        hashes: src.mod_hashes.clone(),
    };
    let engine = RealEngine::with_http(
        vec![
            instance("src", src.game_root.clone(), Launcher::Prism),
            instance("dst", dst_dir.clone(), Launcher::Folder),
        ],
        http,
    )
    .with_snapshot_store(backup::Store::at(store_dir))
    .with_version_cache(Some(cache));

    let plan_events = collect_events(
        &engine,
        EngineCommand::Plan(PlanRequest {
            release_channel: Default::default(),
            from: "src".into(),
            to: Destination::Existing("dst".into()),
            include: vec![
                Category::Mods,
                Category::ModConfigs,
                Category::Worlds,
                Category::Options,
                Category::Servers,
                Category::ResourcePacks,
                Category::ShaderPacks,
                Category::Screenshots,
            ],
            conflict_policy: ConflictPolicy::Overwrite,
            target_version: None,
            mod_selection: None,
            server_remap: Default::default(),
        }),
    )
    .await;
    assert_eq!(plan_events.last(), Some(&Event::Completed));
    let plan = take_plan(&plan_events);

    // Corrupt mod must emit compatibility warning + Skip without stopping valid/newline mods.
    assert!(plan.warnings.contains(&Warning::ReviewCompatibility {
        category: Category::Mods,
        entry: Some("corrupt-broken.jar".into()),
    }));
    assert!(plan.actions.iter().any(|a| {
        a.id == "mod:corrupt-broken.jar" && a.kind == ActionKind::Skip && !a.selected
    }));
    assert!(plan
        .actions
        .iter()
        .any(|a| a.id == "mod:newline-desc-1.2.jar" && a.kind == ActionKind::Copy && a.selected));

    let exec_events = collect_events(
        &engine,
        EngineCommand::Execute {
            plan,
            continue_on_error: false,
        },
    )
    .await;
    assert_eq!(exec_events.last(), Some(&Event::Completed));
    let report = take_report(&exec_events);
    assert!(report.failed.is_empty(), "{:?}", report.failed);

    // Assert exact expected destination tree (session.lock excluded, empty dirs preserved).
    assert!(!dst_dir
        .join("saves/Survival (Overworld)/session.lock")
        .exists());
    assert!(dst_dir
        .join("saves/Survival (Overworld)/datapacks")
        .is_dir());
    assert!(dst_dir.join("saves/Creative Test/playerdata").is_dir());
    assert!(dst_dir
        .join("resourcepacks/Custom Folder Pack/empty_sub")
        .is_dir());
    assert_eq!(snapshot_tree(&dst_dir), expected_base_tree(true));

    // Undo restores the empty destination byte-identically.
    let undo_events = collect_events(
        &engine,
        EngineCommand::Undo {
            snapshot_id: report.snapshot_id.unwrap(),
        },
    )
    .await;
    assert_eq!(undo_events.last(), Some(&Event::Completed));
    assert!(snapshot_tree(&dst_dir).is_empty());
}

#[tokio::test]
async fn realistic_populated_destination_roundtrips_under_all_conflict_policies() {
    for policy in [
        ConflictPolicy::Overwrite,
        ConflictPolicy::Skip,
        ConflictPolicy::KeepBoth,
    ] {
        let tmp = tempfile::tempdir().unwrap();
        let src_dir = tmp.path().join("src_prism");
        let dst_dir = tmp.path().join("dst");
        let store_dir = tmp.path().join("store");
        let cache = tmp.path().join("versions.json");

        // No corrupt mod so matched + unmatched configs all migrate cleanly together.
        let src = RealisticPrismFixture::populate(&src_dir, false);
        fs::create_dir_all(dst_dir.join("saves/Survival (Overworld)/region")).unwrap();
        fs::write(
            dst_dir.join("saves/Survival (Overworld)/level.dat"),
            b"existing-level",
        )
        .unwrap();
        fs::write(
            dst_dir.join("saves/Survival (Overworld)/region/r.0.0.mca"),
            b"existing-region",
        )
        .unwrap();
        fs::create_dir_all(dst_dir.join("config")).unwrap();
        fs::write(dst_dir.join("config/custom_misc.toml"), b"dst = true\n").unwrap();
        fs::create_dir_all(dst_dir.join("resourcepacks")).unwrap();
        fs::write(dst_dir.join("resourcepacks/VanillaTweaks.zip"), b"dst-zip").unwrap();
        fs::create_dir_all(dst_dir.join("shaderpacks")).unwrap();
        fs::write(
            dst_dir.join("shaderpacks/ComplementaryReimagined.zip"),
            b"dst-shader",
        )
        .unwrap();
        fs::create_dir_all(dst_dir.join("screenshots")).unwrap();
        fs::write(
            dst_dir.join("screenshots/2026-04-01_12.00.00 (Base).png"),
            b"dst-png",
        )
        .unwrap();
        fs::write(dst_dir.join("servers.dat"), b"dst-servers").unwrap();
        fs::write(dst_dir.join("options.txt"), b"fov:70\n").unwrap();
        fs::create_dir_all(dst_dir.join("mods")).unwrap();
        fs::write(
            dst_dir.join("mods/sodium-fabric-0.6.0.jar"),
            b"not-overwritten-when-skip",
        )
        .unwrap();

        let before_dst = snapshot_tree(&dst_dir);
        let http = CurrentModrinthHttp {
            hashes: src.mod_hashes.clone(),
        };
        let engine = RealEngine::with_http(
            vec![
                instance("src", src.game_root.clone(), Launcher::Prism),
                instance("dst", dst_dir.clone(), Launcher::Folder),
            ],
            http,
        )
        .with_snapshot_store(backup::Store::at(store_dir))
        .with_version_cache(Some(cache));

        let plan_events = collect_events(
            &engine,
            EngineCommand::Plan(PlanRequest {
                release_channel: Default::default(),
                from: "src".into(),
                to: Destination::Existing("dst".into()),
                include: vec![
                    Category::Mods,
                    Category::ModConfigs,
                    Category::Worlds,
                    Category::Options,
                    Category::Servers,
                    Category::ResourcePacks,
                    Category::ShaderPacks,
                    Category::Screenshots,
                ],
                conflict_policy: policy,
                target_version: None,
                mod_selection: None,
                server_remap: Default::default(),
            }),
        )
        .await;
        assert_eq!(plan_events.last(), Some(&Event::Completed));
        let plan = take_plan(&plan_events);

        let exec_events = collect_events(
            &engine,
            EngineCommand::Execute {
                plan,
                continue_on_error: false,
            },
        )
        .await;
        assert_eq!(exec_events.last(), Some(&Event::Completed));
        let report = take_report(&exec_events);
        assert!(report.failed.is_empty(), "{policy:?}: {:?}", report.failed);

        match policy {
            ConflictPolicy::Overwrite => {
                assert_eq!(
                    fs::read(dst_dir.join("options.txt")).unwrap(),
                    b"lang:en_us\nfov:90\n"
                );
                assert_eq!(
                    fs::read(dst_dir.join("mods/sodium-fabric-0.6.0.jar")).unwrap(),
                    fs::read(src.game_root.join("mods/sodium-fabric-0.6.0.jar")).unwrap()
                );
            }
            ConflictPolicy::Skip => {
                assert_eq!(fs::read(dst_dir.join("options.txt")).unwrap(), b"fov:70\n");
                assert_eq!(
                    fs::read(dst_dir.join("mods/sodium-fabric-0.6.0.jar")).unwrap(),
                    b"not-overwritten-when-skip"
                );
                // Non-conflicting source items still migrated, while skipped mod's linked config is suppressed.
                assert!(dst_dir.join("mods/newline-desc-1.2.jar").exists());
                assert!(dst_dir.join("config/newlinemod.toml").exists());
                assert!(!dst_dir.join("config/sodium-options.json").exists());
            }
            ConflictPolicy::KeepBoth => {
                // Originals preserved and (1) copies created for non-Mods categories; Mods never duplicated.
                assert_eq!(fs::read(dst_dir.join("options.txt")).unwrap(), b"fov:70\n");
                assert_eq!(
                    fs::read(dst_dir.join("options (1).txt")).unwrap(),
                    b"lang:en_us\nfov:90\n"
                );
                assert_eq!(
                    fs::read(dst_dir.join("servers.dat")).unwrap(),
                    b"dst-servers"
                );
                assert_eq!(
                    fs::read(dst_dir.join("servers (1).dat")).unwrap(),
                    b"\x0a\x00\x00servers-payload"
                );
                assert!(dst_dir.join("resourcepacks/VanillaTweaks (1).zip").exists());
                assert!(dst_dir
                    .join("saves/Survival (Overworld) (1)/level.dat")
                    .exists());
                assert!(!dst_dir.join("mods/sodium-fabric-0.6.0 (1).jar").exists());
                assert_eq!(
                    fs::read(dst_dir.join("mods/sodium-fabric-0.6.0.jar")).unwrap(),
                    fs::read(src.game_root.join("mods/sodium-fabric-0.6.0.jar")).unwrap()
                );
            }
        }

        // Undo returns destination byte-identical to its populated pre-execution state.
        let undo_events = collect_events(
            &engine,
            EngineCommand::Undo {
                snapshot_id: report.snapshot_id.unwrap(),
            },
        )
        .await;
        assert_eq!(undo_events.last(), Some(&Event::Completed));
        assert_eq!(
            snapshot_tree(&dst_dir),
            before_dst,
            "destination mismatch after undo for {policy:?}"
        );
    }
}

struct TestEvents;
impl backup::Events for TestEvents {
    fn emit(&self, _: Event) {}
    fn cancelled(&self) -> bool {
        false
    }
}

#[test]
fn phase2_categories_realistic_roundtrip_and_canary() {
    let tmp = tempfile::tempdir().unwrap();
    let src_dir = tmp.path().join("src_prism");
    let dst_dir = tmp.path().join("dst");
    let store_dir = tmp.path().join("store");
    let canary_dir = tmp.path().join("canary");
    fs::create_dir_all(&dst_dir).unwrap();
    fs::create_dir_all(&store_dir).unwrap();
    fs::create_dir_all(&canary_dir).unwrap();
    fs::write(canary_dir.join("untouched.txt"), b"canary-data").unwrap();

    let src = RealisticPrismFixture::populate(&src_dir, false);
    let src_inst = instance("src", src.game_root.clone(), Launcher::Prism);
    let dst_inst = instance("dst", dst_dir.clone(), Launcher::Folder);
    let instances = [src_inst.clone(), dst_inst.clone()];

    let src_canary_before = snapshot_canary(&src.instance_dir);
    let sibling_canary_before = snapshot_canary(&canary_dir);

    let mut server_remap = BTreeMap::new();
    server_remap.insert(
        "Multiplayer_play.example.com_25565".into(),
        "Multiplayer_new.example.net".into(),
    );
    let req = PlanRequest {
        release_channel: Default::default(),
        from: "src".into(),
        to: Destination::Existing("dst".into()),
        include: vec![Category::Xaero, Category::Litematica, Category::Schematics],
        conflict_policy: ConflictPolicy::Overwrite,
        target_version: None,
        mod_selection: None,
        server_remap,
    };

    let mut actions = Vec::new();
    let mut warnings = Vec::new();
    for m in [
        &migrators::xaero::Xaero as &dyn migrators::Migrator,
        &migrators::litematica::Litematica,
        &migrators::schematics::Schematics,
    ] {
        let mut frag = m.plan(&src_inst, &dst_inst, &req).unwrap();
        actions.append(&mut frag.actions);
        warnings.append(&mut frag.warnings);
    }
    let mut plan = Plan {
        fingerprint: String::new(),
        request: req,
        actions,
        warnings,
    };
    plan.fingerprint = backup::fingerprint(&instances, &plan).unwrap();

    let store = backup::Store::at(store_dir);
    let report = store
        .execute(&instances, &plan, false, &TestEvents)
        .unwrap();
    assert!(report.failed.is_empty(), "{:?}", report.failed);

    // Server remap renames destination folder key only, keeping contents unchanged.
    assert!(dst_dir
        .join("xaero/minimap/Multiplayer_new.example.net/dim%0/waypoints.txt")
        .is_file());
    assert!(!dst_dir
        .join("xaero/minimap/Multiplayer_play.example.com_25565")
        .exists());
    assert!(dst_dir
        .join("xaero/world-map/Multiplayer_new.example.net/mw$default_1/region.mca")
        .is_file());
    assert!(dst_dir
        .join("XaeroWaypoints/Multiplayer_legacy.example.org/dim%0/mw$default_1/waypoints.txt")
        .is_file());
    assert!(dst_dir
        .join("config/litematica/litematica_play_example_com.json")
        .is_file());
    assert!(dst_dir.join("config/litematica.json").is_file());
    assert!(dst_dir.join("config/malilib.json").is_file());
    assert!(dst_dir.join("schematics/starter_house.litematic").is_file());
    assert!(dst_dir.join("schematics/tower.schem").is_file());

    assert_eq!(snapshot_canary(&src.instance_dir), src_canary_before);
    assert_eq!(snapshot_canary(&canary_dir), sibling_canary_before);

    let undo = store
        .undo(&instances, &report.snapshot_id.unwrap(), &TestEvents)
        .unwrap();
    assert!(undo.failed.is_empty(), "{:?}", undo.failed);
    assert!(snapshot_tree(&dst_dir).is_empty());
    assert_eq!(snapshot_canary(&src.instance_dir), src_canary_before);
    assert_eq!(snapshot_canary(&canary_dir), sibling_canary_before);
}

#[tokio::test]
async fn messy_edge_cases_readonly_changing_source_trailing_space_and_long_names() {
    // 1. Read-only source & pre-existing read-only destination under Overwrite + Undo.
    {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("src");
        let dst = tmp.path().join("dst");
        let store = tmp.path().join("store");
        let cache = tmp.path().join("versions.json");
        fs::create_dir_all(src.join("resourcepacks")).unwrap();
        fs::create_dir_all(dst.join("resourcepacks")).unwrap();
        let src_file = src.join("resourcepacks/readonly.zip");
        let dst_file = dst.join("resourcepacks/readonly.zip");
        fs::write(&src_file, b"new-readonly-payload").unwrap();
        fs::write(&dst_file, b"old-readonly-payload").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&src_file, fs::Permissions::from_mode(0o444)).unwrap();
            fs::set_permissions(&dst_file, fs::Permissions::from_mode(0o444)).unwrap();
        }
        let before = snapshot_tree(&dst);
        let engine = RealEngine::with_http(
            vec![
                instance("src", src, Launcher::Folder),
                instance("dst", dst.clone(), Launcher::Folder),
            ],
            CurrentModrinthHttp {
                hashes: Default::default(),
            },
        )
        .with_snapshot_store(backup::Store::at(store))
        .with_version_cache(Some(cache));

        let plan = take_plan(
            &collect_events(
                &engine,
                EngineCommand::Plan(PlanRequest {
                    release_channel: Default::default(),
                    from: "src".into(),
                    to: Destination::Existing("dst".into()),
                    include: vec![Category::ResourcePacks],
                    conflict_policy: ConflictPolicy::Overwrite,
                    target_version: None,
                    mod_selection: None,
                    server_remap: Default::default(),
                }),
            )
            .await,
        );
        let exec = collect_events(
            &engine,
            EngineCommand::Execute {
                plan,
                continue_on_error: false,
            },
        )
        .await;
        assert_eq!(exec.last(), Some(&Event::Completed));
        assert_eq!(fs::read(&dst_file).unwrap(), b"new-readonly-payload");
        let report = take_report(&exec);
        let undo = collect_events(
            &engine,
            EngineCommand::Undo {
                snapshot_id: report.snapshot_id.unwrap(),
            },
        )
        .await;
        assert_eq!(undo.last(), Some(&Event::Completed));
        assert_eq!(snapshot_tree(&dst), before);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&src_file, fs::Permissions::from_mode(0o644));
            let _ = fs::set_permissions(&dst_file, fs::Permissions::from_mode(0o644));
        }
    }

    // 2. Source file mutated after Plan must be rejected before modifying destination.
    {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("src");
        let dst = tmp.path().join("dst");
        let store = tmp.path().join("store");
        let cache = tmp.path().join("versions.json");
        fs::create_dir_all(src.join("shaderpacks")).unwrap();
        fs::create_dir_all(dst.join("shaderpacks")).unwrap();
        let src_pack = src.join("shaderpacks/changing.zip");
        fs::write(&src_pack, b"v1-original").unwrap();
        fs::write(dst.join("shaderpacks/changing.zip"), b"dst-preserved").unwrap();
        let before = snapshot_tree(&dst);

        let engine = RealEngine::with_http(
            vec![
                instance("src", src, Launcher::Folder),
                instance("dst", dst.clone(), Launcher::Folder),
            ],
            CurrentModrinthHttp {
                hashes: Default::default(),
            },
        )
        .with_snapshot_store(backup::Store::at(store))
        .with_version_cache(Some(cache));

        let plan = take_plan(
            &collect_events(
                &engine,
                EngineCommand::Plan(PlanRequest {
                    release_channel: Default::default(),
                    from: "src".into(),
                    to: Destination::Existing("dst".into()),
                    include: vec![Category::ShaderPacks],
                    conflict_policy: ConflictPolicy::Overwrite,
                    target_version: None,
                    mod_selection: None,
                    server_remap: Default::default(),
                }),
            )
            .await,
        );
        // Simulate file changing after Plan was prepared.
        fs::write(&src_pack, b"v2-mutated-before-copy").unwrap();
        let exec = collect_events(
            &engine,
            EngineCommand::Execute {
                plan,
                continue_on_error: false,
            },
        )
        .await;
        assert!(matches!(
            exec.last(),
            Some(Event::Error(EngineError::InvalidPlan))
        ));
        assert_eq!(snapshot_tree(&dst), before);
    }

    // 3. Trailing dot/space names rejected by Windows-safe path validation (also on Linux).
    {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("src");
        let dst = tmp.path().join("dst");
        let parent = tmp.path().join("instances");
        let store = tmp.path().join("store");
        let cache = tmp.path().join("versions.json");
        fs::create_dir_all(src.join("screenshots")).unwrap();
        fs::create_dir_all(&dst).unwrap();
        fs::create_dir_all(&parent).unwrap();
        fs::write(src.join("screenshots/ok.png"), b"img").unwrap();
        #[cfg(unix)]
        fs::write(src.join("screenshots/bad_trailing_space "), b"x").unwrap();

        let engine = RealEngine::with_http(
            vec![
                instance("src", src, Launcher::Folder),
                instance("dst", dst, Launcher::Folder),
            ],
            CurrentModrinthHttp {
                hashes: Default::default(),
            },
        )
        .with_new_instance_parent(parent)
        .with_snapshot_store(backup::Store::at(store))
        .with_version_cache(Some(cache));

        #[cfg(unix)]
        let destinations = vec![
            Destination::Existing("dst".into()),
            Destination::NewInstance {
                name: "TrailingDot.".into(),
                version: McVersion {
                    release: "1.21.4".into(),
                    data_version: Some(4189),
                },
                loader: Loader::Fabric,
                launcher: Launcher::Folder,
            },
            Destination::NewInstance {
                name: "TrailingSpace ".into(),
                version: McVersion {
                    release: "1.21.4".into(),
                    data_version: Some(4189),
                },
                loader: Loader::Fabric,
                launcher: Launcher::Folder,
            },
        ];
        #[cfg(not(unix))]
        let destinations = vec![
            Destination::NewInstance {
                name: "TrailingDot.".into(),
                version: McVersion {
                    release: "1.21.4".into(),
                    data_version: Some(4189),
                },
                loader: Loader::Fabric,
                launcher: Launcher::Folder,
            },
            Destination::NewInstance {
                name: "TrailingSpace ".into(),
                version: McVersion {
                    release: "1.21.4".into(),
                    data_version: Some(4189),
                },
                loader: Loader::Fabric,
                launcher: Launcher::Folder,
            },
        ];

        for bad_dest in destinations {
            let evs = collect_events(
                &engine,
                EngineCommand::Plan(PlanRequest {
                    release_channel: Default::default(),
                    from: "src".into(),
                    to: bad_dest,
                    include: vec![Category::Screenshots],
                    conflict_policy: ConflictPolicy::Overwrite,
                    target_version: None,
                    mod_selection: None,
                    server_remap: Default::default(),
                }),
            )
            .await;
            assert!(matches!(evs.last(), Some(Event::Error(_))));
        }
    }

    // 4. Very long file names near the 255-byte component boundary under KeepBoth.
    {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("src");
        let dst = tmp.path().join("dst");
        let store = tmp.path().join("store");
        let cache = tmp.path().join("versions.json");
        fs::create_dir_all(src.join("resourcepacks")).unwrap();
        fs::create_dir_all(dst.join("resourcepacks")).unwrap();

        let long_name = format!("{}.zip", "a".repeat(250)); // 254 bytes
        assert_eq!(long_name.len(), 254);
        fs::write(src.join("resourcepacks").join(&long_name), b"src-long").unwrap();
        fs::write(dst.join("resourcepacks").join(&long_name), b"dst-long").unwrap();

        let engine = RealEngine::with_http(
            vec![
                instance("src", src, Launcher::Folder),
                instance("dst", dst.clone(), Launcher::Folder),
            ],
            CurrentModrinthHttp {
                hashes: Default::default(),
            },
        )
        .with_snapshot_store(backup::Store::at(store))
        .with_version_cache(Some(cache));

        let plan = take_plan(
            &collect_events(
                &engine,
                EngineCommand::Plan(PlanRequest {
                    release_channel: Default::default(),
                    from: "src".into(),
                    to: Destination::Existing("dst".into()),
                    include: vec![Category::ResourcePacks],
                    conflict_policy: ConflictPolicy::KeepBoth,
                    target_version: None,
                    mod_selection: None,
                    server_remap: Default::default(),
                }),
            )
            .await,
        );
        let exec = collect_events(
            &engine,
            EngineCommand::Execute {
                plan,
                continue_on_error: false,
            },
        )
        .await;
        assert_eq!(exec.last(), Some(&Event::Completed));
        let report = take_report(&exec);
        let resolved = report.resolved_destinations.values().next().unwrap();
        let fname = resolved.file_name().unwrap().to_str().unwrap();
        assert!(fname.len() <= 255);
        assert!(fname.ends_with(" (1).zip"));
        assert_eq!(fs::read(dst.join(resolved)).unwrap(), b"src-long");
        assert_eq!(
            fs::read(dst.join("resourcepacks").join(&long_name)).unwrap(),
            b"dst-long"
        );
    }
}

#[tokio::test]
async fn canary_invariants_across_every_category() {
    let tmp = tempfile::tempdir().unwrap();
    let src_dir = tmp.path().join("src_prism");
    let dst_dir = tmp.path().join("dst");
    let store_dir = tmp.path().join("store");
    let canary_dir = tmp.path().join("canary");
    let cache = tmp.path().join("versions.json");
    fs::create_dir_all(&dst_dir).unwrap();
    fs::create_dir_all(&store_dir).unwrap();
    fs::create_dir_all(&canary_dir).unwrap();
    fs::write(canary_dir.join("canary.bin"), b"never-modify-me").unwrap();

    let src = RealisticPrismFixture::populate(&src_dir, false);
    let top_entries_before: BTreeSet<_> = fs::read_dir(tmp.path())
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    let src_canary_before = snapshot_canary(&src.instance_dir);
    let sibling_canary_before = snapshot_canary(&canary_dir);

    let http = CurrentModrinthHttp {
        hashes: src.mod_hashes.clone(),
    };
    let engine = RealEngine::with_http(
        vec![
            instance("src", src.game_root.clone(), Launcher::Prism),
            instance("dst", dst_dir.clone(), Launcher::Folder),
        ],
        http,
    )
    .with_snapshot_store(backup::Store::at(store_dir))
    .with_version_cache(Some(cache));

    let plan = take_plan(
        &collect_events(
            &engine,
            EngineCommand::Plan(PlanRequest {
                release_channel: Default::default(),
                from: "src".into(),
                to: Destination::Existing("dst".into()),
                include: vec![
                    Category::Mods,
                    Category::ModConfigs,
                    Category::Worlds,
                    Category::Options,
                    Category::Servers,
                    Category::ResourcePacks,
                    Category::ShaderPacks,
                    Category::Screenshots,
                ],
                conflict_policy: ConflictPolicy::Overwrite,
                target_version: None,
                mod_selection: None,
                server_remap: Default::default(),
            }),
        )
        .await,
    );
    let exec = collect_events(
        &engine,
        EngineCommand::Execute {
            plan,
            continue_on_error: false,
        },
    )
    .await;
    assert_eq!(exec.last(), Some(&Event::Completed));
    let report = take_report(&exec);
    assert!(report.failed.is_empty());

    // Source and sibling canary hashes + mtimes are unchanged, and no stray root entries appear.
    assert_eq!(snapshot_canary(&src.instance_dir), src_canary_before);
    assert_eq!(snapshot_canary(&canary_dir), sibling_canary_before);
    let top_entries_after_exec: BTreeSet<_> = fs::read_dir(tmp.path())
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(top_entries_after_exec, top_entries_before);

    let undo = collect_events(
        &engine,
        EngineCommand::Undo {
            snapshot_id: report.snapshot_id.unwrap(),
        },
    )
    .await;
    assert_eq!(undo.last(), Some(&Event::Completed));
    assert_eq!(snapshot_canary(&src.instance_dir), src_canary_before);
    assert_eq!(snapshot_canary(&canary_dir), sibling_canary_before);
    let top_entries_after_undo: BTreeSet<_> = fs::read_dir(tmp.path())
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(top_entries_after_undo, top_entries_before);
}
