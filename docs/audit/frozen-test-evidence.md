# Frozen-test evidence

Reconstructed from Git history after the temporary audit directory expired.

## stage1.rs · `d8d0d46`

```diff
@@ -119,0 +120 @@ async fn stages_results_and_conflicted_undo() {
+    assert!(progress.iter().all(|e| matches!(e, Event::Progress { .. })));
@@ -147,0 +149,2 @@ async fn drop_during_directory_copy_preserves_finished_action() {
+    assert_eq!(stream.recv().await, Some(Event::Stage(Stage::Backup)));
+    assert_eq!(stream.recv().await, Some(Event::Stage(Stage::Execute)));
@@ -156,2 +159,2 @@ async fn drop_during_directory_copy_preserves_finished_action() {
-            Event::Error(e) => panic!("{e}"),
-            _ => {}
+            Event::Progress { .. } => {}
+            e => panic!("{e:?}"),
@@ -198 +201 @@ async fn drop_during_directory_copy_preserves_finished_action() {
-        matches!(f.events(undo).await.as_slice(),[..,Event::Report(r),Event::Completed] if r.completed.is_empty() && r.failed.is_empty())
+        matches!(f.events(undo).await.as_slice(),[Event::Stage(Stage::Undo),Event::Stage(Stage::Verify),Event::Report(r),Event::Completed] if r.completed.is_empty() && r.failed.is_empty())
```

## stage1.rs · `e206f0c`

```diff
@@ -80,0 +81,4 @@ impl Fixture {
+        let stream_op = matches!(
+            cmd,
+            EngineCommand::Execute { .. } | EngineCommand::Undo { .. }
+        );
@@ -81,0 +86,3 @@ impl Fixture {
+        if stream_op {
+            assert!(matches!(stream.recv().await, Some(Event::Started { .. })));
+        }
@@ -122 +129 @@ async fn stages_results_and_conflicted_undo() {
-        assert!(progress.iter().any(|e|matches!(e,Event::Progress{action_id,unit:u,done,total} if action_id=="a" && *u==unit && done==total && *done>0)));
+        assert!(progress.iter().any(|e|matches!(e,Event::Progress{action_id,unit:u,done,total,..} if action_id=="a" && *u==unit && done==total && *done>0)));
@@ -132 +139 @@ async fn stages_results_and_conflicted_undo() {
-        matches!(undo.as_slice(),[Event::Stage(Stage::Undo),Event::Stage(Stage::Verify),Event::Report(r),Event::Error(_)] if r.failed[0].action_id=="a" && r.completed.is_empty())
+        matches!(undo.as_slice(),[Event::Stage(Stage::Undo),Event::Stage(Stage::Verify),Event::Report(r),Event::Error(_)] if r.failed[0].kind==FailureKind::UndoConflict && r.failed[0].action_id=="a" && r.completed.is_empty())
@@ -148,0 +156 @@ async fn drop_during_directory_copy_preserves_finished_action() {
+    assert!(matches!(stream.recv().await, Some(Event::Started { .. })));
@@ -245,0 +254 @@ async fn action_failure_reports_before_error_in_both_modes() {
+        assert!(matches!(stream.recv().await, Some(Event::Started { .. })));
@@ -290,0 +300 @@ async fn backup_failure_after_allocation_reports_snapshot() {
+    assert!(matches!(rx.recv().await, Some(Event::Started { .. })));
```

## stage1.rs · `a68a89a`

```diff
@@ -108,0 +109,2 @@ async fn stages_results_and_conflicted_undo() {
+    let mut unsupported = p.request.clone();
+    unsupported.include = vec![Category::Xaero];
@@ -110 +112 @@ async fn stages_results_and_conflicted_undo() {
-        matches!(f.events(EngineCommand::Plan(p.request.clone())).await.as_slice(),[Event::Error(EngineError::Failed(s))] if s.contains("not implemented"))
+        matches!(f.events(EngineCommand::Plan(unsupported)).await.as_slice(),[Event::Error(EngineError::Failed(s))] if s.contains("not implemented"))
```

## stage2.rs · `10e0f69`

```diff
@@ -426,2 +426,2 @@ async fn existing_target_obeys_policy_and_undo_preserves_external_edits() {
-            assert_ne!(resolved, old);
-            assert_eq!(fs::read(&old).unwrap(), b"unrelated");
+            assert_eq!(resolved, old);
+            assert_eq!(tree(&f.path("target/mods")).len(), 1);
```

## stage2.rs · `d50a75b`

```diff
@@ -333,0 +335 @@ async fn selection_is_a_pair_and_delete_cannot_run_alone() {
+        p.actions[1].selected = false;
@@ -467,0 +470,4 @@ async fn keep_both_replaces_a_renamed_destination_mod() {
+    assert_eq!(p.actions.len(), 2);
+    assert!(matches!(p.actions[0].kind, ActionKind::Download { .. }));
+    assert_eq!(p.actions[1].kind, ActionKind::Delete);
+    assert_ne!(p.actions[0].source, p.actions[1].destination);
```

## stage2.rs · `c444d5a`

```diff
@@ -392,0 +393,3 @@ async fn cancel_during_download_keeps_the_old_file_and_reports() {
+    assert!(r.failed.iter().any(|f| f.reason.contains("a.jar")
+        && f.reason.contains("a-next.jar")
+        && f.reason.contains("same mod ID")));
```

## real.rs · `bb63432`

```diff
@@ -90,0 +91,8 @@ async fn real_archive_to_mock_http() {
+    let (event, files) = engine
+        .query_with_files(EngineCommand::Mods {
+            instance: "a".into(),
+        })
+        .await
+        .unwrap();
+    assert!(matches!(event,Event::Mods(rows) if rows.len()==files.len()));
+    assert_eq!(files, [path.clone(), mods.join("bad.jar")]);
```

## real.rs · `9a86576`

```diff
@@ -115,0 +118,3 @@ async fn real_archive_to_mock_http() {
+    assert_eq!(rows[0].file_name, "地図.jar");
+    assert_eq!(rows[0].project_id.as_deref(), Some("example"));
+    assert_eq!(rows[0].installed_version_id.as_deref(), Some("1"));
@@ -119 +124,5 @@ async fn real_archive_to_mock_http() {
-            version: "2".into()
+            version: "2".into(),
+            version_id: "2".into(),
+            file_name: "map-next.jar".into(),
+            url: "https://example.invalid/map-next.jar".into(),
+            sha512: "f".repeat(128)
@@ -123 +132,5 @@ async fn real_archive_to_mock_http() {
-    assert_eq!(rows[1].status, UpdateStatus::Unknown);
+    assert_eq!(rows[1].file_name, "bad.jar");
+    assert_eq!(rows[1].id, "bad.jar");
+    assert_eq!(rows[1].project_id, None);
+    assert_eq!(rows[1].installed_version_id, None);
+    assert!(matches!(&rows[1].status,UpdateStatus::Unreadable{reason} if !reason.is_empty()));
```

## mock.rs · `273aff8`

```diff
@@ -5 +5,5 @@ async fn events(cmd: EngineCommand) -> Vec<Event> {
-    let mut rx = MockEngine.submit(cmd);
+    collect(&MockEngine::default(), cmd).await
+}
+
+async fn collect(engine: &MockEngine, cmd: EngineCommand) -> Vec<Event> {
+    let mut rx = engine.submit(cmd);
@@ -16 +20,3 @@ async fn preview() -> Plan {
-        to: "prism".into(),
+        to: Destination::Existing("prism".into()),
+        target_version: None,
+        conflict_policy: ConflictPolicy::Overwrite,
@@ -41 +47,5 @@ async fn review_and_execute() {
-    let result = events(EngineCommand::Execute(p)).await;
+    let result = events(EngineCommand::Execute {
+        plan: p,
+        continue_on_error: false,
+    })
+    .await;
@@ -79 +89,5 @@ async fn reject_modified_destination() {
-        events(EngineCommand::Execute(p)).await,
+        events(EngineCommand::Execute {
+            plan: p,
+            continue_on_error: false
+        })
+        .await,
```

## mock.rs · `c909df9`

```diff
@@ -18,0 +19 @@ async fn preview() -> Plan {
+        mod_selection: None,
@@ -231,0 +233 @@ async fn updates_require_review() {
+        mod_selection: None,
```

## mock.rs · `ab7efbe`

```diff
@@ -9 +9 @@ async fn collect(engine: &MockEngine, cmd: EngineCommand) -> Vec<Event> {
-    let mut rx = engine.submit(cmd);
+    let mut rx = engine.submit(cmd.clone());
@@ -10,0 +11,6 @@ async fn collect(engine: &MockEngine, cmd: EngineCommand) -> Vec<Event> {
+    if matches!(
+        cmd,
+        EngineCommand::Execute { .. } | EngineCommand::Undo { .. }
+    ) {
+        assert!(matches!(rx.recv().await, Some(Event::Started { .. })));
+    }
@@ -65,0 +72 @@ async fn review_and_execute() {
+                bytes_done: bytes,
```

## Gates before restoration

```text
crates/backup/src/tests.rs:237: #[cfg(unix)]
crates/backup/src/tests.rs:624:     #[cfg(unix)]
crates/backup/src/tests.rs:635: #[cfg(windows)]
crates/backup/src/tests.rs:653: #[cfg(unix)]
crates/backup/src/tests.rs:684: #[cfg(unix)]
crates/engine/Cargo.toml:12: required-features = ["mock"]
crates/engine/tests/perf.rs:22:     #[cfg(target_os = "linux")]
crates/engine/tests/perf.rs:42:     #[cfg(target_os = "linux")]
crates/engine/tests/perf.rs:111: #[ignore]
crates/engine/tests/perf.rs:206: #[ignore]
crates/engine/tests/perf.rs:321: #[ignore]
crates/engine/tests/stage1.rs:304: #[cfg(unix)]
crates/engine/tests/stage2_5.rs:463:         #[cfg(unix)]
crates/engine/tests/stage2_5.rs:517:         #[cfg(unix)]
crates/engine/tests/stage2_5.rs:595:         #[cfg(unix)]
crates/engine/tests/stage2_5.rs:611:         #[cfg(unix)]
crates/engine/tests/stage2_5.rs:633:         #[cfg(not(unix))]
crates/engine/tests/support/stage3.rs:554: #[cfg(unix)]
crates/engine/tests/support/stage3.rs:597: #[cfg(unix)]
```

Only the mock target gate was added to an existing test. The other gates were present when their tests or cases were added.

## Applied restoration · `ae53c88`

```diff
diff --git a/crates/engine/tests/stage1.rs b/crates/engine/tests/stage1.rs
index f98f932..40f6043 100644
--- a/crates/engine/tests/stage1.rs
+++ b/crates/engine/tests/stage1.rs
@@ -126,6 +126,13 @@ async fn stages_results_and_conflicted_undo() {
     assert!(action.selected);
     assert!(!plan.fingerprint.is_empty());
     assert!(!f.store.exists());
+    let mut empty = p.request.clone();
+    empty.include.clear();
+    assert!(
+        matches!(f.events(EngineCommand::Plan(empty)).await.as_slice(),
+            [Event::Error(EngineError::Failed(reason))] if reason.contains("select at least one migration category"))
+    );
+    assert!(!f.store.exists());
     let mut tampered = p.clone();
     tampered.actions[0].destination = "../escaped".into();
     assert_eq!(
```

## Applied restoration · `b955dc0`

```diff
diff --git a/crates/engine/tests/stage2.rs b/crates/engine/tests/stage2.rs
index 1cb116a..daad63b 100644
--- a/crates/engine/tests/stage2.rs
+++ b/crates/engine/tests/stage2.rs
@@ -417,7 +417,7 @@ async fn existing_target_obeys_policy_and_undo_preserves_external_edits() {
             .warnings
             .iter()
             .any(|w| matches!(w, Warning::DestinationExists { .. })));
-        let r = f.run(p, false).await;
+        let mut r = f.run(p, false).await;
         assert!(r.failed.is_empty());
         if policy == ConflictPolicy::Skip {
             assert!(r.completed.is_empty());
@@ -431,6 +431,13 @@ async fn existing_target_obeys_policy_and_undo_preserves_external_edits() {
         if policy == ConflictPolicy::KeepBoth {
             assert_eq!(resolved, old);
             assert_eq!(tree(&f.path("target/mods")).len(), 1);
+            f.undo(r.clone()).await;
+            assert_eq!(fs::read(&old).unwrap(), b"unrelated");
+            let mut retry = f.request("target");
+            retry.conflict_policy = ConflictPolicy::KeepBoth;
+            r = f.run(f.plan(retry).await, false).await;
+            assert!(r.failed.is_empty());
+            assert_eq!(fs::read(&resolved).unwrap(), DATA);
         }
         fs::write(&resolved, b"edited").unwrap();
         let events = f
```

## Applied restoration · `64c7581`

```diff
diff --git a/crates/engine/tests/stage2.rs b/crates/engine/tests/stage2.rs
index daad63b..38351e3 100644
--- a/crates/engine/tests/stage2.rs
+++ b/crates/engine/tests/stage2.rs
@@ -333,6 +333,20 @@ async fn selection_is_a_pair_and_delete_cannot_run_alone() {
         }
         assert_eq!(p.actions.len(), 2);
         p.actions[0].selected = false;
+        let orphan = f
+            .events(EngineCommand::Execute {
+                plan: p.clone(),
+                continue_on_error: true,
+            })
+            .await;
+        assert!(matches!(
+            orphan.as_slice(),
+            [Event::Started { .. }, Event::Error(EngineError::Failed(reason))]
+                if reason.contains("orphaned Delete")
+        ));
+        assert!(!f.path("store").exists());
+        assert!(f.path("source/mods/a.jar").exists());
+        assert!(!f.path("source/mods/a-next.jar").exists());
         p.actions[1].selected = false;
         assert!(f.run(p, true).await.completed.is_empty());
         assert!(f.path("source/mods/a.jar").exists());
```

## Applied restoration · `05c3bd7`

```diff
diff --git a/Cargo.lock b/Cargo.lock
index 800cbf7..be7d6ed 100644
--- a/Cargo.lock
+++ b/Cargo.lock
@@ -1211,6 +1211,7 @@ version = "0.1.0"
 dependencies = [
  "backup",
  "carryover-types",
+ "engine",
  "flate2",
  "migrators",
  "providers",
diff --git a/crates/engine/Cargo.toml b/crates/engine/Cargo.toml
index a9256c4..091f0e8 100644
--- a/crates/engine/Cargo.toml
+++ b/crates/engine/Cargo.toml
@@ -7,10 +7,6 @@ publish = false
 [features]
 mock = []

-[[test]]
-name = "mock"
-required-features = ["mock"]
-
 [dependencies]
 carryover-types.workspace = true
 tokio.workspace = true
@@ -21,6 +17,7 @@ migrators = {path="../migrators"}
 providers = { path = "../providers" }

 [dev-dependencies]
+engine = { path = ".", features = ["mock"] }
 flate2 = "1"
 serde_json.workspace = true
 tempfile = "3"
```
