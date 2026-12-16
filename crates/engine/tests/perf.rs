use carryover_types::*;
use engine::Engine;
use flate2::write::GzEncoder;
use flate2::Compression;
use providers::RustlsHttp;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use tempfile::TempDir;

fn perf_tempdir() -> TempDir {
    let var_tmp = Path::new("/var/tmp");
    if var_tmp.is_dir() {
        tempfile::tempdir_in(var_tmp).expect("tempdir in /var/tmp")
    } else {
        tempfile::tempdir().expect("tempdir")
    }
}

fn current_rss_bytes() -> u64 {
    #[cfg(target_os = "linux")]
    {
        if let Ok(status) = fs::read_to_string("/proc/self/status") {
            for line in status.lines() {
                if let Some(rest) = line.strip_prefix("VmRSS:") {
                    if let Some(kb) = rest
                        .split_whitespace()
                        .next()
                        .and_then(|s| s.parse::<u64>().ok())
                    {
                        return kb * 1024;
                    }
                }
            }
        }
    }
    0
}

fn peak_rss_bytes() -> u64 {
    #[cfg(target_os = "linux")]
    {
        if let Ok(status) = fs::read_to_string("/proc/self/status") {
            for line in status.lines() {
                if let Some(rest) = line.strip_prefix("VmHWM:") {
                    if let Some(kb) = rest
                        .split_whitespace()
                        .next()
                        .and_then(|s| s.parse::<u64>().ok())
                    {
                        return kb * 1024;
                    }
                }
            }
        }
    }
    0
}

fn minimal_level_dat() -> Vec<u8> {
    fn put_str(buf: &mut Vec<u8>, s: &str) {
        buf.extend_from_slice(&(s.len() as u16).to_be_bytes());
        buf.extend_from_slice(s.as_bytes());
    }
    let mut raw = Vec::new();
    raw.push(10);
    put_str(&mut raw, "");
    raw.push(10);
    put_str(&mut raw, "Data");
    raw.push(3);
    put_str(&mut raw, "DataVersion");
    raw.extend_from_slice(&4189i32.to_be_bytes());
    raw.push(10);
    put_str(&mut raw, "Version");
    raw.push(8);
    put_str(&mut raw, "Name");
    put_str(&mut raw, "1.21.4");
    raw.push(0);
    raw.push(0);
    raw.push(0);

    let mut enc = GzEncoder::new(Vec::new(), Compression::default());
    enc.write_all(&raw).unwrap();
    enc.finish().unwrap()
}

fn make_instance(id: &str, root: PathBuf) -> Instance {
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

async fn run_command(engine: &engine::RealEngine<RustlsHttp>, cmd: EngineCommand) -> Vec<Event> {
    let mut rx = engine.submit(cmd);
    let mut out = Vec::new();
    while let Some(ev) = rx.recv().await {
        out.push(ev);
    }
    out
}

#[ignore]
#[tokio::test]
async fn perf_20000_small_files() {
    let tmp = perf_tempdir();
    let src = tmp.path().join("src");
    let dst = tmp.path().join("dst");
    let store_dir = tmp.path().join("store");
    let cache = tmp.path().join("versions.json");
    fs::create_dir_all(src.join("saves/perf_world/data")).unwrap();
    fs::create_dir_all(&dst).unwrap();
    fs::write(src.join("saves/perf_world/level.dat"), minimal_level_dat()).unwrap();

    // 20 buckets of 1,000 tiny files (= 20,000 small files in one realistic tree).
    for bucket in 0..20 {
        let dir = src.join(format!("saves/perf_world/data/b{bucket:02}"));
        fs::create_dir_all(&dir).unwrap();
        for idx in 0..1000 {
            let file = dir.join(format!("f{idx:04}.dat"));
            fs::write(file, format!("payload-{bucket}-{idx}").as_bytes()).unwrap();
        }
    }

    let engine = engine::RealEngine::with_http(
        vec![
            make_instance("src", src.clone()),
            make_instance("dst", dst.clone()),
        ],
        RustlsHttp::new().unwrap(),
    )
    .with_snapshot_store(backup::Store::at(store_dir))
    .with_version_cache(Some(cache));

    let rss_before = current_rss_bytes();
    let t_plan = Instant::now();
    let plan_events = run_command(
        &engine,
        EngineCommand::Plan(PlanRequest {
            release_channel: Default::default(),
            from: "src".into(),
            to: Destination::Existing("dst".into()),
            include: vec![Category::Worlds],
            conflict_policy: ConflictPolicy::Overwrite,
            target_version: None,
            mod_selection: None,
            server_remap: Default::default(),
        }),
    )
    .await;
    let plan_elapsed = t_plan.elapsed();
    let plan = plan_events
        .iter()
        .find_map(|e| match e {
            Event::PlanReady(p) => Some(p.clone()),
            _ => None,
        })
        .expect("plan ready");

    let t_exec = Instant::now();
    let exec_events = run_command(
        &engine,
        EngineCommand::Execute {
            plan,
            continue_on_error: false,
        },
    )
    .await;
    let exec_elapsed = t_exec.elapsed();
    let hwm_after = peak_rss_bytes();

    let progress_count = exec_events
        .iter()
        .filter(|e| matches!(e, Event::Progress { .. }))
        .count();
    let report = exec_events
        .iter()
        .find_map(|e| match e {
            Event::Report(r) => Some(r.clone()),
            _ => None,
        })
        .expect("report");
    assert!(report.failed.is_empty(), "{:?}", report.failed);
    assert_eq!(exec_events.last(), Some(&Event::Completed));
    assert!(dst.join("saves/perf_world/data/b19/f0999.dat").exists());

    eprintln!(
        "PERF 20k files: plan={:?}, execute={:?}, progress_events={}, rss_before={} MiB, peak_hwm={} MiB",
        plan_elapsed,
        exec_elapsed,
        progress_count,
        rss_before / (1024 * 1024),
        hwm_after / (1024 * 1024),
    );
    let _ = rss_before;
    let _ = hwm_after;
}

#[ignore]
#[tokio::test]
async fn perf_three_one_gib_files() {
    let tmp = perf_tempdir();
    let src = tmp.path().join("src");
    let dst = tmp.path().join("dst");
    let store_dir = tmp.path().join("store");
    let cache = tmp.path().join("versions.json");
    fs::create_dir_all(src.join("resourcepacks")).unwrap();
    fs::create_dir_all(&dst).unwrap();

    const ONE_GIB: u64 = 1024 * 1024 * 1024;
    for idx in 0..3 {
        let path = src.join(format!("resourcepacks/large_{idx}.zip"));
        let mut f = File::create(&path).unwrap();
        // Sparse 1 GiB file with non-zero pattern at head and tail.
        f.write_all(format!("HEADER-{idx}").as_bytes()).unwrap();
        f.set_len(ONE_GIB).unwrap();
        use std::io::Seek;
        f.seek(io::SeekFrom::End(-16)).unwrap();
        f.write_all(format!("TAIL-MARKER-{idx:04}").as_bytes())
            .unwrap();
    }

    let engine = engine::RealEngine::with_http(
        vec![
            make_instance("src", src.clone()),
            make_instance("dst", dst.clone()),
        ],
        RustlsHttp::new().unwrap(),
    )
    .with_snapshot_store(backup::Store::at(store_dir))
    .with_version_cache(Some(cache));

    let rss_before = current_rss_bytes();
    let t_plan = Instant::now();
    let plan_events = run_command(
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
    .await;
    let plan_elapsed = t_plan.elapsed();
    let plan = plan_events
        .iter()
        .find_map(|e| match e {
            Event::PlanReady(p) => Some(p.clone()),
            _ => None,
        })
        .expect("plan ready");

    let t_exec = Instant::now();
    let exec_events = run_command(
        &engine,
        EngineCommand::Execute {
            plan,
            continue_on_error: false,
        },
    )
    .await;
    let exec_elapsed = t_exec.elapsed();
    let rss_after = current_rss_bytes();
    let hwm_after = peak_rss_bytes();

    let progress_events: Vec<&Event> = exec_events
        .iter()
        .filter(|e| matches!(e, Event::Progress { .. }))
        .collect();
    let final_bytes_done = progress_events
        .iter()
        .rev()
        .find_map(|e| match e {
            Event::Progress { bytes_done, .. } => Some(*bytes_done),
            _ => None,
        })
        .unwrap_or(0);
    assert_eq!(final_bytes_done, 3 * ONE_GIB);
    assert_eq!(exec_events.last(), Some(&Event::Completed));

    // Bounded memory: never buffer any 1 GiB file in memory.
    let rss_delta = rss_after.saturating_sub(rss_before);
    assert!(
        rss_delta < 256 * 1024 * 1024,
        "RSS grew too much ({} MiB), suggesting large buffers",
        rss_delta / (1024 * 1024)
    );
    let secs = exec_elapsed.as_secs_f64().max(1e-6);
    let mib_per_sec = (3.0 * 1024.0) / secs;
    // Expect <= ~25 progress/s across duration + 6 final events (Bytes + Items for 3 actions).
    let max_expected = (secs / 0.05).ceil() as usize + 20;
    assert!(
        progress_events.len() <= max_expected,
        "too many progress events ({} > {max_expected})",
        progress_events.len()
    );

    eprintln!(
        "PERF 3x1GiB: plan={:?}, execute={:?} ({:.1} MiB/s), progress_events={}, rss_delta={} MiB, peak_hwm={} MiB",
        plan_elapsed,
        exec_elapsed,
        mib_per_sec,
        progress_events.len(),
        rss_delta / (1024 * 1024),
        hwm_after / (1024 * 1024),
    );
    let _ = Duration::from_secs(0);
}

#[ignore]
#[tokio::test]
async fn perf_list_200_snapshots() {
    let tmp = perf_tempdir();
    let src = tmp.path().join("src");
    let dst = tmp.path().join("dst");
    let store_dir = tmp.path().join("store");
    let cache = tmp.path().join("versions.json");
    fs::create_dir_all(src.join("screenshots")).unwrap();
    fs::create_dir_all(&dst).unwrap();

    // Create 200 snapshots, each backing up a real file (and keep a 1 GiB sparse
    // file in dst overwritten by another 1 GiB sparse file in one snapshot? Even
    // 200 snapshots with realistic multi-MiB payloads would take ages if hashed!).
    let engine = engine::RealEngine::with_http(
        vec![
            make_instance("src", src.clone()),
            make_instance("dst", dst.clone()),
        ],
        RustlsHttp::new().unwrap(),
    )
    .with_snapshot_store(backup::Store::at(store_dir))
    .with_version_cache(Some(cache));

    // Seed dst/screenshots/shot.png with a 64 MiB sparse payload on the first pass
    // and execute 200 small incremental snapshots of screenshots.
    let big_payload = 64 * 1024 * 1024u64;
    for i in 0..200u32 {
        // Keep 199 small snapshots and 1 snapshot whose backup/target is large?
        // Actually put distinct 4 KiB files so 200 plans/executes finish fast, plus one 50 MiB file in snap 0.
        for f in fs::read_dir(src.join("screenshots")).unwrap() {
            fs::remove_file(f.unwrap().path()).unwrap();
        }
        let name = format!("shot_{i:03}.png");
        let path = src.join("screenshots").join(&name);
        if i == 0 {
            let f = File::create(&path).unwrap();
            f.set_len(big_payload).unwrap();
        } else {
            fs::write(&path, format!("frame-{i}").as_bytes()).unwrap();
        }
        let plan_events = run_command(
            &engine,
            EngineCommand::Plan(PlanRequest {
                release_channel: Default::default(),
                from: "src".into(),
                to: Destination::Existing("dst".into()),
                include: vec![Category::Screenshots],
                conflict_policy: ConflictPolicy::Overwrite,
                target_version: None,
                mod_selection: None,
                server_remap: Default::default(),
            }),
        )
        .await;
        let plan = plan_events
            .into_iter()
            .find_map(|e| match e {
                Event::PlanReady(p) => Some(p),
                _ => None,
            })
            .unwrap();
        let exec = run_command(
            &engine,
            EngineCommand::Execute {
                plan,
                continue_on_error: false,
            },
        )
        .await;
        assert_eq!(exec.last(), Some(&Event::Completed));
    }

    let t_list = Instant::now();
    let list_events = run_command(&engine, EngineCommand::ListSnapshots).await;
    let list_elapsed = t_list.elapsed();

    let snaps = list_events
        .iter()
        .find_map(|e| match e {
            Event::Snapshots(s) => Some(s.clone()),
            _ => None,
        })
        .expect("snapshots");
    assert_eq!(snaps.len(), 200);
    assert!(snaps.iter().all(|s| s.can_undo));
    assert!(
        list_elapsed < Duration::from_secs(2),
        "ListSnapshots took too long ({list_elapsed:?}); must not hash payloads"
    );
    eprintln!("PERF 200 snapshots ListSnapshots: {list_elapsed:?}");
}
