# Carryover Backend Handoff (`feat/backend`)

> Self-contained engineering handoff for continuing backend development on `Carryover` (`Rust 2021` workspace, toolchain pinned in [`rust-toolchain.toml`](rust-toolchain.toml) to `1.100.1`). Last updated at commit `98e3b82` on branch `feat/backend` (with `main` merged at `e8a2796`).

---

## 1. Crate Responsibilities & Lane Ownership

Per [`AGENTS.md`](AGENTS.md), backend owns `scanner`, `providers`, `resolver`, `migrators`, `backup`, `engine`, and `launchers`; `ui` owns `crates/ui`; `crates/types` is **locked** outside explicitly approved contract commits; changes to `cli` and root workspace files must be coordinated cleanly.

| Crate | Path | Responsibility |
|---|---|---|
| `carryover-types` (`v0.7.0`) | `crates/types/` | Pure `serde` + `thiserror` shared contract (`Instance`, `Category`, `Action`, `ActionKind`, `PlanRequest`, `Plan`, `Warning`, `SnapshotInfo`, `Report`, `FailureKind`, `EngineCommand`, `Event`, `McVersion`, `VersionKind`, `MinecraftVersionInfo`, `DetectedCategory`). Zero I/O; non-UTF-8 native paths fail serialization rather than mutating lossily. |
| `backup` | `crates/backup/` | Capability-based (`cap_std`) path validation, disjoint root checks, `session.lock` / `store.lock` acquisition, plan fingerprinting & preflight (`prepare.rs`), free-space check, atomic `.carryover-tmp-UUID` staging & verification (`atomic.rs`), snapshot execution & rollback (`execute.rs`), reverse-order restoration & directory cleanup (`undo.rs`), snapshot inventory & `journal.log` compaction (`store.rs`), and transient-error bounded retry (`retry.rs`). |
| `scanner` | `crates/scanner/` | Read-only mod archive scanner for `mods/*.jar` (Fabric, Quilt, Forge, NeoForge, legacy formats) using bounded ZIP reads and SHA-512 hashing. Tolerates raw control chars/newlines inside JSON metadata; emits `Unreadable` rather than aborting scans. |
| `providers` | `crates/providers/` | Allowlisted HTTPS clients (`reqwest` + `rustls`, no redirects, explicit size/time caps) for Modrinth (`api.modrinth.com`, `cdn.modrinth.com`, rate-gated, SHA-512 + size checked downloads) and Mojang (`piston-meta.mojang.com/mc/game/version_manifest_v2.json` cached 24h on disk), plus curated + world-derived Minecraft `DataVersion` lookup (`mojang.rs`). |
| `migrators` | `crates/migrators/` | Read-only discovery (`detect_all`), bounded gzip NBT inspection (`worlds.rs`, `schematics.rs`), options/version inspection (`options.rs`), and plan-fragment generation across `Worlds`, `Servers`, `Options`, `ModConfigs`, `ResourcePacks`, `ShaderPacks`, `Xaero`, `Litematica`, `Schematics`, and `Screenshots`. Never writes files (`apply` refuses direct execution). |
| `launchers` | `crates/launchers/` | Read-only discovery of Vanilla (`launcher_profiles.json`) and Prism (`instances/*/instance.cfg`, `mmc-pack.json`) instances plus explicit folder registration (`folder_with`). Never modifies existing launcher config files. |
| `resolver` | `crates/resolver/` | Trait stub (`Resolver`) only; dependency/conflict resolution is not yet implemented (`RealEngine` emits `Warning::MissingDependency` for absent required Modrinth dependencies). |
| `engine` | `crates/engine/` | Implements `Engine` (`RealEngine` default, plus `MockEngine` strictly gated behind Cargo feature `mock` — off by default). Coordinates async Tokio channels, Mojang/Modrinth lookups, `migrators`, `scanner`, blocking `backup::Store` execution/undo workers, `Cancellation`, and 20 Hz `ProgressThrottle`. |
| `carryover-cli` (`carryover`) | `crates/cli/` | `clap` CLI (`instances`, `versions`, `mods`, `plan`, `run`) backed exclusively by `RealEngine` without `mock`. |
| `ui` | `crates/ui/` | Slint + `winit` desktop UI (UI lane owned; currently compiles only after updating post-merge `PlanRequest` initializers for `types v0.7.0`, see Known Gaps). |

---

## 2. Manifest, Snapshot & Event Contracts

Full schemas and lifecycle tables live in:
- **Snapshot layout, manifest JSON fields, state machine, crash recovery, and platform audit**: [`STAGE-1.md`](STAGE-1.md) (`## Snapshot layout`, `## Manifest recovery`, `## Platform audit`).
- **v0.5 / v0.6 event sequences, pairing invariants, download timeouts, and CLI usage**: [`README.md`](README.md) (`## RealEngine filesystem event sequences`, `## Shared contract v0.6`, `### Mod action pairing`).
- **v0.5 mod planning/download rules & Stage 3 multi-category rules**: [`STAGE-2.md`](STAGE-2.md), [`STAGE-3.md`](STAGE-3.md).

### Summary of Contract Versions & Runtime Additions Since Stage 3

- **Contract `0.6.0`** (`7c2db2c`):
  - Added `EngineCommand::ListMinecraftVersions` -> `Event::MinecraftVersions(Vec<MinecraftVersionInfo>)` (`McVersion` + `VersionKind::{Release, Snapshot}`).
  - Added `EngineCommand::Detect { instance }` -> `Event::Detected(Vec<DetectedCategory>)` (`category`, `entries`, `files`, `bytes`; empty categories omitted).
  - `Warning::ReviewCompatibility` gained `#[serde(default)] entry: Option<String>` (per-entry warnings capped at `50` per category + 1 category-level `entry: None` remainder warning).
- **Contract `0.7.0`** (`e42828a`):
  - `PlanRequest` gained `#[serde(default)] pub server_remap: BTreeMap<String, String>` (empty map = no remap; v0.5 and v0.6 JSON payloads load cleanly via serde defaults).
- **Stage 2.5 Executor / Store Implementation Details (no wire contract change)**:
  - **Manifest Journaling (`journal.log`)**: For snapshots with `records.len() > 64` (`JOURNAL_THRESHOLD`), `execute` and `undo` write compact newline-delimited JSON state transitions to `<snapshot>/journal.log` rather than atomically rewriting multi-megabyte `manifest.json` twice per file, and compact into `manifest.json` before unlinking `journal.log` on clean exit/rollback. `store::load` replays all `\n`-terminated journal entries if a process crashes mid-run. Plans `<= 64` records continue updating `manifest.json` inline so external `manifest.json` readers immediately observe `"pending"` on crash.
  - **`ListSnapshots` (`Store::list_inner`)**: Uses metadata-only `Record::metadata_restorable` (checks path presence, file type, and byte length) rather than SHA-256 hashing every payload file; `Undo` (`Record::restore`) still performs full SHA-256 verification before any write/delete and preserves external edits (`FailureKind::UndoConflict`).
  - **20 Hz Progress Throttling (`Sink` / `ProgressThrottle`)**: `RealEngine` limits intermediate (`done < total`) `Event::Progress` events to at most one per `50 ms` per operation while always accounting every 64 KiB block in `bytes_done` and always emitting final (`done >= total`) action progress events.
  - **Bounded Transient I/O Retry (`retry.rs`)**: `retry_io` retries open/rename/unlink operations on transient OS errors (`WouldBlock`, Unix `EBUSY`/`EAGAIN`, Windows `PermissionDenied` and raw `5 | 32 | 33`) up to 5 attempts (`50 ms`, `150 ms`, `450 ms`, `1000 ms` backoff), excluding lock files and root opening.

---

## 3. Safety Rules & Covering Tests

**Frozen Test Policy**: Existing tests in `crates/backup/src/tests.rs`, `crates/engine/tests/stage1.rs`, `crates/engine/tests/stage2.rs`, and `crates/engine/tests/support/stage3.rs` are **frozen** and must never be edited, deleted, ignored, or weakened without explicit approval.

| Safety Rule / Invariant | Covering Tests |
|---|---|
| Sources never modified; source & sibling canary mtimes/hashes untouched across execute + undo | `backup::tests::backup_overwrite_delete_and_repeat_undo`, `backup::tests::generated_tree_roundtrips`, `stage2_5::canary_invariants_across_every_category`, `stage2_5::phase2_categories_realistic_roundtrip_and_canary`, `scanner::tests::mixed_scan_is_read_only` |
| Strict root confinement, disjoint roots, canonical paths, escape/traversal rejection | `backup::tests::reject_traversal_and_foreign_roots`, `backup::tests::symlinks_escape_neither_root`, `backup::tests::undo_rejects_manifest_escape_and_invalid_id`, `stage2::reject_unsafe_names_and_urls` |
| Symlinks / reparse points skipped (and warned) during traversal; never followed | `backup::tests::symlinks_escape_neither_root` (`#[cfg(unix)]`), `backup::tests::windows_directory_links_and_separator_aliases` (`#[cfg(windows)]`), `scanner::tests::does_not_follow_links` |
| Portable filename checks (Windows device names, trailing space/dot, separators, normalization/case collisions, >260-char/long names) | `backup::tests::portable_collisions_and_long_unicode_paths`, `stage3::portable_collision_and_unsupported_categories_refused`, `stage3::keep_both_at_component_limit_preserves_original`, `stage3::unreadable_world_and_long_names_in_new_instance`, `stage2_5::messy_edge_cases_readonly_changing_source_trailing_space_and_long_names` |
| Staged atomic publication (`temp` + `sync_all` + SHA-256 + prior-dest check + no-replace/rename) & post-write verification | `backup::tests::fresh_publication_is_private_and_leaves_one_name`, `backup::tests::corruption_and_continue_policy`, `backup::tests::final_verification_reports_all_external_changes`, `stage2_5::messy_edge_cases_readonly_changing_source_trailing_space_and_long_names` |
| Plan fingerprint immutability; reject modified source/dest or tampered plan before backup | `backup::tests::selection_skip_and_staleness`, `backup::tests::changed_second_preimage_aborts_entire_backup`, `stage2_5::messy_edge_cases_readonly_changing_source_trailing_space_and_long_names`, `mock::stale_preview_rejected_before_backup` |
| Backup-first execution order, backup failure aborts before execution, preflight free-space margin | `engine::stage1::stages_results_and_conflicted_undo`, `engine::stage1::backup_failure_after_allocation_reports_snapshot`, `backup::tests::backup_failure_never_executes`, `backup::tests::free_space_margin_and_busy_world`, `stage3::world_payload_is_charged_before_backup` |
| Game-running detection (`session.lock` / `saves/*/session.lock` Java interoperability) & skipping lock files during copy | `backup::tests::world_copy_leaves_session_locks_local`, `backup::tests::free_space_margin_and_busy_world`, `backup::tests::java_style_lock_blocks_a_second_process`, `engine::stage1::refusal_busy_game_and_unallocated_backup_failure`, `stage3::busy_world_and_cancel_during_copy`, `stage2_5::realistic_tree_roundtrips_all_enabled_categories_including_corrupt_and_newline_mods` |
| Exclusive snapshot store lock (`store.lock`), FD leak immunity, no auto-deletion, force confirmation for `DeleteSnapshot` | `backup::tests::store_releases_lock_even_if_a_descriptor_survives`, `backup::tests::count_interrupted_snapshots_and_preserve_contents`, `engine::stage1::cancel_keeps_report_and_deletion_requires_confirmation` |
| Exact undo, external edit preservation (`UndoConflict`), legacy manifests, and crash recovery (both inline `manifest.json` & `journal.log` replay) | `backup::tests::changed_files_and_corrupt_backups_are_conflicts`, `backup::tests::original_boolean_manifest_is_still_undoable`, `backup::tests::crash_between_publish_and_mark_recovers_matching_files_only`, `backup::store::tests::list_checks_metadata_only_while_undo_verifies_hashes`, `backup::store::tests::journal_crash_recovery_replays_pending_records_above_threshold`, `stage2::existing_target_obeys_policy_and_undo_preserves_external_edits`, `stage3::every_category_in_one_snapshot`, `stage2_5::realistic_populated_destination_roundtrips_under_all_conflict_policies` |
| Transient file-lock retry & bounded exhaustion error naming locked file (non-transient errors never retried) | `backup::retry::tests::retries_transient_errors_up_to_five_attempts_and_names_file_on_exhaustion`, `backup::retry::tests::never_retries_non_transient_errors` |
| Event stream ordering (`Started` first, `Report` before terminal error, cancellation by `Cancel` and receiver drop, `continue_on_error`, 20 Hz progress throttle) | `engine::stage1::action_failure_reports_before_error_in_both_modes`, `engine::stage1::drop_during_directory_copy_preserves_finished_action`, `engine::stage1::cancel_keeps_report_and_deletion_requires_confirmation`, `engine::real::tests::progress_throttling_caps_rate_keeps_final_and_exact_bytes_with_fake_clock` |
| Mod pairing invariant, selection rules, in-place MC version mismatch refusal, KeepBoth never duplicates jars, linked-config safety | `stage2::in_place_overwrite_pairs_by_adjacency_and_exact_path`, `stage2::selection_is_a_pair_and_delete_cannot_run_alone`, `stage2::in_place_and_same_name_roundtrip`, `stage2::retirement_ids_use_the_installed_filename`, `stage2::keep_both_replaces_a_renamed_destination_mod`, `stage3::unticked_mod_and_mixed_conflict_policies`, `stage3::failed_download_does_not_publish_linked_configs`, `v06::in_place_mods_plan_refuses_mismatched_target_version` |
| Network host allowlist, HTTPS only, no redirects, SHA-512 & size bounds, rate-limit retry, primary-only updates, slow-CDN budget | `providers::mojang::tests::host_allowlist_enforces_https_and_exact_hosts`, `providers::mojang::tests::fetches_caches_respects_expiry_and_works_offline`, `providers::modrinth::tests::a_secondary_file_is_never_offered_as_an_update`, `providers::modrinth::tests::{bounded_retry_and_errors, slow_cdn_uses_per_jar_budget, batching_and_limits, download_rate_gate_and_timeout, matches_by_hash_and_version_id}`, `stage2::{bad_download_preserves_installed_and_existing_target, network_failure_policy, cancel_during_download_keeps_the_old_file_and_reports}`, `real::real_archive_to_mock_http` |
| `v0.6` & `v0.7` contract guarantees (Mojang cache, `Detect`, 50-cap compatibility warnings, `level.dat` DataVersion precedence, `server_remap`, Xaero/Litematica/Schematics migrators) | `types::tests::{v06_compatibility, v07_compatibility}`, `v06::{detect_command_exposes_nonempty_categories_only, versions_uses_manifest_cache_world_map_and_instance_fallback, compatibility_warnings_populate_entries_and_cap_at_fifty_per_category, world_data_version_preferred_over_curated_table_on_mismatch}`, `providers::mojang::tests::{world_data_version_overrides_disagreeing_curated_entry, curated_data_versions_strictly_increase_with_release_order}`, `migrators::tests::phase2_migrators_detect_and_check_schematic_headers_and_xaero_remaps`, `stage2_5::phase2_categories_realistic_roundtrip_and_canary` |
| Launcher discovery safety (no mutations to existing files; unrecognized components do not imply Vanilla) | `launchers::tests::{vanilla_uses_recent_profile_and_ignores_malformed_metadata, an_unrecognized_prism_component_does_not_imply_vanilla, chosen_folder_requires_a_marker, custom_instance_directories, vanilla_profile_and_versions, platform_roots}` |

---

## 4. Phases Completed & Current Status

- **Phase 0 (CI & Pairing Invariants)**: Done. Fixed CI failures, pinned Rust toolchain (`1.100.1`), added `--locked` & caching to [`.github/workflows/ci.yml`](.github/workflows/ci.yml), verified and documented in-place Overwrite `Download` + `Delete` pairing invariant (`stage2::in_place_overwrite_pairs_by_adjacency_and_exact_path`).
- **Phase 1 (`types v0.6`, Mojang Versions, `Detect`, Feature-gated `mock`, CLI Cleanup)**: Done (`7c2db2c`..`3f6f7b4`, plus `22603d7`, `1998110`). Added `ListMinecraftVersions`, `Detect`, capped per-entry `ReviewCompatibility`, opted `MockEngine` behind `mock` feature, removed synthetic/real-mods split from `carryover-cli`, refused mismatched `target_version` on in-place `Mods` updates, and preferred `level.dat` `DataVersion` over curated table entries on disagreement.
- **Phase 2 (Xaero, Litematica, Schematics + `types v0.7` `server_remap`)**: **Migrators and contract (`0.7.0`) implemented (`e42828a`, `4b45530`), planner wiring pending frozen-test decision** (see Known Gaps #2).
  - Xaero migrator (`crates/migrators/src/xaero.rs`) supports modern `xaero/minimap` + `xaero/world-map` and legacy `XaeroWaypoints` + `XaeroWorldMap`, validates `Multiplayer_<key>` prefixes and portable destination folder names, detects colliding targets (`Skip`/`Overwrite`/`KeepBoth`), and renames only destination folder keys without modifying file contents.
  - Litematica (`crates/migrators/src/litematica.rs`) covers `config/litematica`, `config/malilib`, `config/litematica.json`, `config/malilib.json`.
  - Schematics (`crates/migrators/src/schematics.rs`) copies `schematics/` bytes unchanged and reads bounded gzip NBT `MinecraftDataVersion` / `DataVersion` headers to emit downgrade/compatibility warnings.
- **Stage 2.5 (Hardening, Scaling, Throttling, Realistic Fixtures, Canary, Perf)**: Done (`e29f380`..`98e3b82`). Latest Linux release perf run (`cargo test --release -p engine --test perf -- --ignored --nocapture`):
  - `perf_20000_small_files`: `plan=4.225782382s`, `execute=146.796251837s`, `progress_events=2415`, `rss_before=5 MiB`, `peak_hwm=29 MiB`.
  - `perf_three_one_gib_files`: `plan=37.652160044s`, `execute=194.042585174s` (`15.8 MiB/s`), `progress_events=836`, `rss_delta=0 MiB`, `peak_hwm=6 MiB`.
  - `perf_list_200_snapshots`: `362.565942ms`.
- **Phase 3 (Prism Instance Creation, `.mrpack` Export/Import, Duplicate/Client-only/Dependency Analysis, Config Diff)**: **Not started**. Per workflow rules, propose contract additions to `crates/types` in a short note and await explicit approval before modifying `crates/types`.

---

## 5. Known Gaps & Open Issues

1. **`crates/ui` does not currently compile against `carryover-types 0.7.0` after `main` merge (`e8a2796`)**:
   - Running `cargo clippy --workspace --all-targets -- -D warnings` or `cargo test --workspace` fails in [`crates/ui/src/controller.rs`](crates/ui/src/controller.rs) at lines **580**, **3418**, and **3575** (`missing field server_remap in initializer of carryover_types::PlanRequest`). Left untouched by the backend lane under the no-UI-edit rule; either coordinate with the UI lane or request explicit permission for a mechanical compile-fix commit (`server_remap: Default::default()`).
2. **`Xaero`, `Litematica`, and `Schematics` remain gated in `RealEngine::plan`**:
   - [`crates/engine/src/real/planner.rs`](crates/engine/src/real/planner.rs#L26-L35) still rejects `Category::Xaero | Category::Litematica | Category::Schematics` with `"planning this category is not implemented yet"` because frozen assertions [`stage1.rs:110-115`](crates/engine/tests/stage1.rs#L110-L115) and [`stage3.rs:211-221`](crates/engine/tests/support/stage3.rs#L211-L221) expect refusal. Wait for user authorization to update those two frozen assertions when wiring Phase 2 into `planner.rs` (including applying `server_remap` folder-key validation there).
3. **Xaero singleplayer world-key verification**:
   - Singleplayer Xaero subkeys vary by Xaero version/installation (folder name vs world seed/UUID). Confirmed only via `/tmp` copy inspection that Xaero singleplayer data copies safely as-is; singleplayer folders are never remapped (and only `Multiplayer_` keys are accepted by `server_remap`).
4. **Windows read-only destination overwrite/unlink limit**:
   - Overwriting or deleting a pre-existing file marked `0o444` passes on Unix (`stage2_5::messy_edge_cases_...`, gated `#[cfg(unix)]`), where directory write permissions govern unlink/rename. On Windows, overwriting or removing a file carrying `FILE_ATTRIBUTE_READONLY` is **not** stripped automatically before `rename` / `remove_file` and remains a known risk until exercised on Windows.
5. **Cancellation latency on large directory actions**:
   - Explicit `EngineCommand::Cancel` stops at action boundaries, which for `Worlds` means finishing the current entire world copy (receiver drop interrupts mid-copy). `stage1::drop_during_directory_copy_preserves_finished_action` relies on `sync_all` + `digest` taking longer than async channel wakeup to drop the receiver before `group` finishes; while passing 20/20 locally on Linux, verify no flake under macOS `F_BARRIERFSYNC` / Windows runners.
6. **Perf `#[ignore]` telemetry & CI `ui` tests**:
   - Memory bounds in [`crates/engine/tests/perf.rs`](crates/engine/tests/perf.rs) read `/proc/self/status` on Linux (`0` on Windows/macOS). The UI test `capture_demo` remains `#[ignore]` (requires Wayland + Spectacle).

---

## 6. What Could Not Be Verified Locally (Linux-Only Environment)

All runs were executed locally on Linux (`x86_64`, ext4/tmpfs). Neither `windows-latest` nor `macos-latest` CI runs have been observed for the recent Phase 2 and Stage 2.5 commits:

- **Windows (unverified locally)**:
  - `retry_io` transient Win32 sharing/access codes (`5 | 32 | 33` in `crates/backup/src/retry.rs`).
  - Reparse-point / NTFS junction detection (`file_attributes() & 0x400`) in `crates/backup/src/paths.rs` (`windows_directory_links_and_separator_aliases`).
  - No-clobber new-file publication via `Dir::hard_link` fallback (`crates/backup/src/atomic.rs#L145-L146`) and filesystem types without hard-link support.
  - Exclusive locking semantics against real Java `FileChannel` on Windows without POSIX locks (`paths::locks`).
  - Canonical extended (`\\?\`) root handling, trailing-space/dot normalization, ACL inheritance (no Unix `0o600`), and `FILE_ATTRIBUTE_READONLY` overwrite/unlink behavior.
- **macOS (unverified locally)**:
  - `rustix::fs::renameat_with(..., RENAME_EXCL)` on APFS (`atomic.rs`).
  - Darwin unified `flock`/POSIX lock behavior (`#[cfg(all(unix, not(target_os = "macos")))]` in `paths.rs#L125-L130`) with a live JVM process.
  - APFS Unicode normalization/case-insensitivity edge cases under `paths::key` and `DirCache::occupied`.
  - Cancellation timing in `stage1::drop_during_directory_copy_preserves_finished_action` under APFS `sync_all`.
- **Live environment integration (never run against live data per policy)**:
  - No execution or undo ran against real player instances, live `~/.local/share/carryover/snapshots`, live Modrinth/Mojang endpoints during tests (all HTTP tests used fake transports; only `cargo run -p carryover-cli -- instances` ran read-only discovery).

---

## 7. Quick Resume Checklist for Next Backend Agent

```sh
# 1. Run backend clippy + tests (until crates/ui/src/controller.rs adds server_remap):
cargo fmt --check
cargo clippy -p carryover-types -p scanner -p providers -p resolver -p migrators -p backup -p launchers -p engine -p carryover-cli --all-targets -- -D warnings
cargo clippy -p engine --all-targets --features mock -- -D warnings
cargo test -p carryover-types -p scanner -p providers -p resolver -p migrators -p backup -p launchers -p engine -p carryover-cli
cargo test -p engine --features mock

# 2. Once crates/ui compiles, run the mandatory full workspace check + CI matrix:
cargo fmt && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace
```
