# Carryover UI handoff

## Branch and delivery status

The Task 1 read-only audit started at `f001aee` on `feat/ui`. The tag `antigravity-ui-end` points to that same commit. The tag comparison showed an empty diff. The workspace declares `carryover-types` 0.6.0. There is no `ROADMAP.md` in this checkout. The README event table and the files in this crate are the references for the current UI. Wait for the maintainer's go before merging main for v0.7. If the merge conflicts on `server_remap` in a plan request literal, keep exactly one `server_remap: Default::default()` in that literal.

| Baseline | Shipped in the tagged code |
| --- | --- |
| Phase 0 | Same-version in-place Mods updates, paired review, operation cancellation, reports, backup management, and configured new instance parent. |
| Phase 1 | Production startup uses RealEngine. MockEngine is a dev dependency. Empty screens, version selector using `ListMinecraftVersions`, release/snapshot filter and offline fallback. |
| Phase 2a | Migrate runs `Detect` for the selected source and displays category counts and sizes, with loading and failure states. |
| Phase 2b | Combined supported Stage 3 categories, existing and new destinations, richer review with per-entry warnings, config badges, world sizes and safety copy. |
| Phase 2c | Tagged commits `8f11483`, `b872763`, `0c5ea46`, `4c2d0c0` and `f001aee` add write guards, friendly errors and details export, dialog keyboard handling, the startup snapshot notice and portability fixes. The follow-up audit below records the remaining gaps. |
| Task 4 | Xaero, Litematica, Schematics and the Xaero server remap editor are deferred until the backend merge is confirmed. |

## Architecture

- [main.rs](src/main.rs) creates the Slint window, RealEngine and AppController. UI callbacks send typed `ControllerCommand` values to the controller. The `UiSink` implementation queues `UiUpdate` values on the Slint event loop through a weak window handle. Native views map to models and window properties on that thread.
- [controller.rs](src/controller.rs) owns `WorkerState` on a Tokio worker. `run_worker` multiplexes commands, discovery, picker results and engine streams. `active_receivers` keeps each stream by local operation ID until its terminal event or unexpected closure. Operation IDs also protect views from stale responses. An ongoing run retains its originating engine for cancellation even if discovery rebuilds the current engine. Navigation can initiate reads and changes the visible screen while active streams continue.
- [migration.rs](src/migration.rs) projects detected categories, populates destination choices, handles prefill from Mods, and constructs the migration request. The controller constructs a separate same-version Mods-only in-place request using installed filenames and project IDs. Mods going to a different Minecraft version route to Migrate.
- [review.rs](src/review.rs) projects and groups the retained plan, deduplicates streamed and embedded warnings, validates Delete pairings and changes selection through `toggle`. Execute consumes the retained plan once. The review revision is carried through the Slint gate and checked against the live revision at submission.
- [run.rs](src/run.rs) reduces Started, stage and progress events. It uses cumulative bytes when supplied and a per-action item fallback. `CancelRun` can queue until Started supplies the engine operation ID. The separate Cancel stream and original run stream are drained independently. [result.rs](src/result.rs) combines the retained Report and terminal outcome, including failures, Undo conflicts, resolved destinations and duplicate-version warnings.
- [backups.rs](src/backups.rs) projects snapshot summaries; the controller refreshes them after runs and on opening Backups. Recovery eligibility comes from `can_undo`. The backend rechecks recovery conditions during Undo.
- [preferences.rs](src/controller/preferences.rs) loads the allow-listed JSON in the platform config directory and writes changed settings through a temporary file and atomic persist. It stores theme, manual folder metadata and confirmations, hash consent, the new instance parent and startup notice tracking. Non-Unicode folder paths have a native representation. Legacy and newer fields can be read. Reset removes only the settings file. Missing manual folders remain visible but are omitted from runtime roots.
- [errors.rs](src/errors.rs) maps typed errors and backend failure text to user-facing summaries. Technical details are home-redacted. The save action redacts the text again and uses an explicit native file picker.

## Write paths and guard coverage

All three command submissions are in `WorkerState::handle_command` in [controller.rs](src/controller.rs). Exact destination handling for snapshots has the limitation described below.

| UI entry | Worker command and guards | Regression test in controller.rs |
| --- | --- | --- |
| Mods or Migrate → Plan review → Run | `Execute` requires the closed-game confirmation, current review revision, a resolvable destination, a valid plan and a selected non-Skip action. It checks for a conflicting run or pending plan and submits the original plan after selection edits. | `audit_execute_requires_safety_gate_retains_plan_and_invalidates_on_toggle`, `review_preserves_plan_deduplicates_warnings_and_executes_once` |
| Report or Backups → Undo | `Undo` requires the checkbox, a current snapshot with `can_undo`, a nonempty resolved path label and an idle worker. | `audit_undo_requires_safety_gate_and_snapshot_path`, `backups_refresh_preserves_receivers_and_checks_undo_availability` |
| Backups → Delete backup | `DeleteBackup` requires the checkbox, a listed snapshot, a nonempty resolved path label and an idle worker. The initial command uses `force=false`. A refusal for outstanding changes can authorize a separate irreversible confirmation for that snapshot. | `audit_delete_snapshot_requires_safety_gate_and_force_confirmation` |

| Additional safety rule | Coverage |
| --- | --- |
| Only Mods can run in place, at the current Minecraft version. Ticked update selection uses installed filename and project ID. Mods exclude KeepBoth. Deferred categories are blocked. | `phase0_real_mod_update_flow_gates_execution_pairs_delete_and_cancels_cleanly`, `mods_update_allows_same_version_and_blocks_cross_version_with_migrate_prefill`, migration test `request_allows_combined_stage3_categories_and_blocks_keep_both_with_mods`, `phase2_real_stage3_planning_and_execution_across_combined_categories`. |
| Keep in-place action IDs opaque. Validate adjacency, exact path spelling and matched selection for changed filenames. Reject unsafe plans and ignore a direct toggle of a Delete. | `phase0_real_mod_update_flow_gates_execution_pairs_delete_and_cancels_cleanly`, `phase0_unsafe_update_plan_and_gamerunning_and_new_parent_are_handled`. Cross-instance handling differs as noted below. |
| Gate hash checks on informed consent and confirmed loader/version. Keep missing folders out of engine discovery and remove folder links without touching their data. | `real_mode_gates_first_check_with_hash_notice_and_formats_unknown_and_file_errors`, `unresolved_loader_or_version_blocks_update_check_until_confirmed`, `settings_restart_keeps_missing_folder_out_of_discovery_until_it_returns`, `add_folder_validates_mods_subfolder_and_remove_keeps_disk_untouched`. |
| New instances require a configured existing parent. Prism uses the child `.minecraft` game folder. | `phase0_unsafe_update_plan_and_gamerunning_and_new_parent_are_handled`. |
| Keep receivers through navigation, read a Report before finalizing on either terminal, and use the Started operation ID for Cancel. | `planning_validates_input_and_survives_navigation`, `report_survives_both_terminals_and_confirmed_cancel`, `phase0_real_mod_update_flow_gates_execution_pairs_delete_and_cancels_cleanly`. |
| Respect structured failure kinds and project actual CopyAs destinations. Count progress without doubling byte and item events. | Result test `resolved_names_and_undo_conflicts_are_separate`, run test `mixed_units_do_not_double_count_an_action`. |
| Run, Undo, Cancel run, Delete and Reset dialogs default to Cancel, Escape dismisses, and Enter cannot confirm. | `dialog_safety_escape_cancels_and_enter_never_confirms_destructive_actions` drives Slint with a headless test platform. |
| Preferences tolerate invalid and missing files, round-trip native paths, skip identical writes and reset without removing neighbors. | Tests in `controller/preferences.rs`, including `missing_corrupt_and_unreadable_use_defaults_without_writing` and `atomic_round_trip_skips_unchanged_and_reset_preserves_neighbors`. |
| Backup before publishing, fingerprint and stale-plan checks, source preservation, post-write verification, symlink handling, session locks, and Undo hash checks. | Engine and backup invariants. UI tests exercise the contract and preserve its input. See the [backend safety matrix](../../STAGE-1.md#manifest-recovery). |

## Phase 2c follow-up audit

1. **Write paths.** The three write-command tests are present. Undo and Delete currently recompute a path label and check only that it is nonempty. After restart, `SnapshotInfo.name` carries the destination ID and the exact new-instance path is missing from the in-memory run cache. The dialog can show the configured parent or an ID instead of the exact game folder. The Delete dialog likewise describes the affected instance without displaying the snapshot directory being removed. Review the contract for durable destination and backup paths before claiming exact-path coverage. Undo and Delete also lack the review revision binding used by Execute. Cross-instance mod retirement uses adjacent actions plus the backend's `mod:` / `retire:` ID convention. It checks the pair when a Delete is present, but the plan does not tell the UI when a missing Delete was required. The in-place validator has the stricter exact-path check.
2. **Friendly errors.** Friendly summaries, redacted details and a Save details button are present. Mapper tests cover representative variants and redaction. A native save-picker export is not covered by automated tests. `EngineError::Failed` has no structured cause, so specific mapping depends on message text and unknown messages use a generic fallback.
3. **Dialog safety.** The headless regression covers default focus, Escape and Enter for the five dialogs. Tab handling lives in the modal focus scopes. Verify native keyboard behavior on additional platforms.
4. **Startup notice.** `initialize` requests snapshots and the worker picks the newest by creation time and ID. Failed actions qualify directly. An error or cancellation with no failed actions qualifies when the UI recorded that snapshot ID and the engine reports `can_undo`. Dismissal persists by snapshot ID. The existing test is `startup_notice_surfaces_for_unclean_snapshot_and_persists_dismissal_per_id`. The initial listing can run before discovery registers real instance roots, which can make `can_undo` false. There is no automatic second listing at discovery completion. A process crash before the UI records the outcome also leaves no UI marker to identify a zero-failure unclean run.
5. **Portability.** Preferences use platform config locations and native paths. Relative paths use `Path` operations. The backup date formatter invokes platform-specific `date` or PowerShell and falls back to a Unix timestamp on failure. Error-detail redaction has HOME / USERPROFILE fallbacks and uses a lossy conversion of the home directory for text matching. That conversion does not feed an operation path, but redaction for non-Unicode spellings needs further verification. Spectacle appears only in the ignored screenshot tests. Windows and macOS builds, picker behavior, date formatting and keyboard behavior were not verified in this audit.

## Working and verification

Own only `crates/ui`. Coordinate shared workspace changes and keep the types and backend crates untouched. Keep commits focused and justify any new dependency. Use temporary game and snapshot roots for execution tests and keep credentials out of logs, fixtures and preferences. Use `cargo build -p ui` after changes. From the workspace root, run:

```sh
cargo fmt && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace
cargo run -p carryover-cli -- instances
```

Check the diff after workspace formatting. Keep any unrelated formatting out of UI commits.

Screenshots are opt-in with a focused Carryover window on Wayland and Spectacle installed. Pass a new empty absolute output directory. Each scene produces `-light.png` and `-dark.png` files. Run one capture test at a time.

```sh
shot_dir="$(mktemp -d)"
CARRYOVER_SHOTS="$shot_dir" cargo test -p ui capture_phase2c -- --ignored
```

In [screenshots.rs](src/controller/tests/screenshots.rs), `capture_phase0` covers Mods and its write flow, `capture_phase1` covers empty screens, `capture_phase2a` covers Detect states, `capture_phase2b` covers Migrate review and Progress, and `capture_phase2c` covers the Home notice, Report details and Undo and Delete dialogs. `capture_demo` is the older mock Progress, Report and Backups capture. The Task 1 handoff makes no screen changes.

Task 1 verification on Linux passed `cargo build -p ui` and the full workspace
format, Clippy and test command above. The UI suite reported 40 passed and six
ignored screenshot tests. The CLI smoke test completed with a temporary home
and XDG directories. This documentation-only task did not rerun the captures.
