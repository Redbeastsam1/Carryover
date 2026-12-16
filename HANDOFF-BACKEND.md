# Carryover Backend Handoff (`feat/backend`)

> Self-contained engineering handoff for continuing backend development on `Carryover` (`Rust 2021` workspace, toolchain pinned in [`rust-toolchain.toml`](rust-toolchain.toml) to `1.100.1`). Updated after the Phase 2 planner takeover on `feat/backend`. The starting commit was `7d515c3`.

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
| `ui` | `crates/ui/` | Slint + `winit` desktop UI (UI lane owned. Its request literals initialize the v0.7 remap field). |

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

**Frozen Test Policy**. Existing tests in `crates/backup/src/tests.rs` and under `crates/engine/tests/` require explicit approval for edits, deletion, or changes in coverage. See the history audit below.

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
- **Phase 2 (Xaero, Litematica, Schematics + `types v0.7` `server_remap`)**: **Wired into RealEngine planning.** The initial v0.7 contract and migrators landed in `e42828a` and `4b45530`. See the takeover details below.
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

1. **Xaero singleplayer world-key verification**:
   - Singleplayer Xaero subkeys vary by Xaero version/installation (folder name vs world seed/UUID). Confirmed only via `/tmp` copy inspection that Xaero singleplayer data copies safely as-is; singleplayer folders are never remapped (and only `Multiplayer_` keys are accepted by `server_remap`).
2. **Windows read-only destination overwrite/unlink limit**:
   - Overwriting or deleting a pre-existing file marked `0o444` passes on Unix (`stage2_5::messy_edge_cases_...`, gated `#[cfg(unix)]`), where directory write permissions govern unlink/rename. On Windows, overwriting or removing a file carrying `FILE_ATTRIBUTE_READONLY` is **not** stripped automatically before `rename` / `remove_file` and remains a known risk until exercised on Windows.
3. **Cancellation latency on large directory actions**:
   - Explicit `EngineCommand::Cancel` stops at action boundaries, which for `Worlds` means finishing the current entire world copy (receiver drop interrupts mid-copy). `stage1::drop_during_directory_copy_preserves_finished_action` relies on `sync_all` + `digest` taking longer than async channel wakeup to drop the receiver before `group` finishes; while passing 20/20 locally on Linux, verify no flake under macOS `F_BARRIERFSYNC` / Windows runners.
4. **Perf `#[ignore]` telemetry & CI `ui` tests**:
   - Memory bounds in [`crates/engine/tests/perf.rs`](crates/engine/tests/perf.rs) read `/proc/self/status` on Linux (`0` on Windows/macOS). The UI test `capture_demo` remains `#[ignore]` (requires Wayland + Spectacle).

---

## 6. What Could Not Be Verified Locally (Linux-Only Environment)

The takeover checks ran on Linux. Native Windows and macOS runs for these commits remain unverified. This includes Phase 2 link/reparse-point handling, remap names and collision behavior on NTFS/APFS, long paths, and the existing executor concerns below.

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
- **Live environment integration**:
  - Takeover tests used temporary fixtures and fake HTTP. No manual run against a live installation or a copy of one was needed.

---

## 7. Phase 2 takeover

The takeover code commits are `39c5938` (UI compile fix), `19ce5fe` (migrator validation), and `506e263` (planner wiring and integration coverage).

- The worktree was clean at `7d515c3`. `origin/feat/backend` was verified at
  `71095d0`. The 37 commits already local at takeover are listed below. There was no `ROADMAP.md`.
  Source inspection confirmed journal compaction, metadata-only snapshot listing,
  the 20 Hz progress throttle, and bounded transient I/O retries. The historical
  throughput benchmarks were outside the takeover checks.
- Contract v0.7 was already present. `migration.rs` already initialized
  `server_remap` via `6203a3a`. The additional UI compile commit initializes the
  field in three remaining controller literals.
- RealEngine now accepts Xaero, Litematica and Schematics with the other supported
  categories. Empty requests and non-Mods in-place requests still fail validation.
  Dedicated Xaero and Litematica actions own their known config paths when selected
  with Mod Configs. They use the same mod selection and dependency gating as other
  config actions.
- Xaero remaps require the Xaero category and exact source folder keys starting
  with `Multiplayer_`. Both keys must be portable single components. Duplicate
  targets and collisions with other planned keys are checked with Unicode
  normalization and uppercase conversion consistent with backup path keys. An existing
  exact destination can still use Overwrite, Skip or KeepBoth. KeepBoth can choose
  a numbered destination. Singleplayer paths copy as-is.
- The three migrators reject unsafe components and links at action roots or in
  their parents. The executor skips links nested within directory actions and emits
  `SymlinkSkipped`. Schematics use bounded gzip NBT reads and emit a per-entry
  `ReviewCompatibility` when the schematic is newer or either data version is unknown. Such files
  can still be copied as bytes. The reviewed plan keeps the original v0.7 request.
- Integration tests cover all 11 categories, all four Xaero layouts, exact
  resulting and restored trees, duplicate and hostile remaps, Unix unsafe names
  and source links, and corrupt schematic headers. All Execute and Undo checks
  used generated temporary game and snapshot roots. Mods used fake HTTP.

## 8. Frozen-test history at takeover

The audit covers commits through `7d515c3`. First additions were located with
`git log --diff-filter=A`. Subsequent patches and combined merge diffs were
checked. Merges carry changes listed below and introduce no additional test
edits. No whole test or audited file was removed. **NOT APPROVED** means the
change falls outside the approval list for this audit, even if it strengthens
coverage or adapts an older contract. Historical changes were left in place.

Paths other than the backup row are relative to `crates/engine/tests/`.

| File | First added | Later changes and disposition |
|---|---|---|
| `crates/backup/src/tests.rs` | `4033e6d` | **APPROVED** `e6999f8`, `940a4f9`, `70fe49b`, `d5f52ab`, `720837d` added tests or supporting code for those additions. **APPROVED** `77ee5ee` added the request default. |
| `mock.rs` | `e96158c` | **NOT APPROVED** `273aff8` changed the engine helper and preview/execute calls to v0.2. **NOT APPROVED** `c909df9` added mod selection defaults to existing requests. **NOT APPROVED** `ab7efbe` added the Started check in the shared helper and bytes_done to the progress assertion. **APPROVED** new tests in `273aff8` and `c909df9`, and request defaults in `77ee5ee`. The manifest at `0ce788a` gated the entire test target behind mock, with no test body changes. |
| `real.rs` | `5698ab2` | **NOT APPROVED** `bb63432` inserted query_with_files and path/count assertions into the existing test. **NOT APPROVED** `9a86576` changed the HTTP fixture and extended the Available assertion, added file/provider IDs and replaced the corrupt-row Unknown assertion with Unreadable. |
| `stage1.rs` | `0716bce` | **NOT APPROVED** `d8d0d46` added progress/stage checks, replaced the cancellation loop match and tightened the repeated-undo sequence. **NOT APPROVED** `e206f0c` added Started checks, adapted the progress pattern and required UndoConflict. **NOT APPROVED** `a68a89a` changed the general Plan refusal to Xaero-only. **APPROVED** new tests in `d8d0d46` and `e206f0c`, and request default in `77ee5ee`. |
| `stage2.rs` | `a13481b` | **APPROVED** new tests in `a76f67d`, `bfa2ea6`, `10e0f69`, `891c22a` (includes the new Stage 3 module), `d50a75b` (including its new fake fixture mode), and request default in `77ee5ee`. **NOT APPROVED** `10e0f69` replaced distinct resolution and original-byte assertions with same-path resolution and a one-jar count. **NOT APPROVED** `c444d5a` added a failure reason assertion. **NOT APPROVED** `d50a75b` unticked Delete as well as Download in the existing selection test and added four assertions to the renamed destination test. Its new pairing test independently verifies orphan rejection. |
| `support/stage3.rs` | `891c22a` | **APPROVED** `99e25b1` added tests, and `0b44f0a` added the `a.toml` and `old` entry fields to the two compatibility assertions. |
| `v06.rs` | `0b44f0a` | **APPROVED** `3f6f7b4` and `22603d7` added tests. **APPROVED** `77ee5ee` added request defaults to both existing literals. |
| `perf.rs` | `ef7726d` | No later edits. All three benchmarks were introduced as ignored. |
| `stage2_5.rs` | `98e3b82` | No later edits. |
| `support/realistic.rs` | `98e3b82` | No later edits. Fixture helpers only. |

The approved takeover changes replace the Xaero refusal in `stage1.rs` with
an exact single-action assertion and the three Phase 2 refusals in
`support/stage3.rs` with exact mixed-plan assertions. The Screenshots
portable collision refusal still runs and all Category variants now have
planners. Additional integration tests are independent of the frozen ones.

### Unpushed at takeover

```text
684011f ui: adopt v0.5 progress totals, dependency warnings and structured conflicts
08c1658 ui: cancel through the originating engine and drain both streams
d50a75b Reject orphaned in-place mod deletes and verify UI pairing rules
ef9186b ui: request in-place plans for checked available mod updates
557629f ui: validate adjacent retirement actions and review each mod as one choice
ae81b14 ui: require a closed-game confirmation and bind real execution to the reviewed request
f5700cb ui: flag duplicate versions on interrupted updates and refresh recovery status
08bb993 ui: confirm real undo and protect recoverable backups from accidental removal
fed5892 ui: use exact 'Old files' wording in real update safety gate
a5b52ec ui: add new-instance folder setting and Phase 0 test coverage
c69452c ui: add Phase 0 Light and Dark screenshot capture
7c2db2c types: bump to 0.6.0 with versions, detect, and compatibility entry
802d8fb migrators: add detect_all, world data-version map, and ReviewCompatibility entries
3da12a8 providers: add Mojang version manifest v2 client, cache, and verified DataVersion table
6863207 ui: gate in-place mod updates to same MC version and prefill Migrate otherwise
0b44f0a engine: implement ListMinecraftVersions, Detect, and capped ReviewCompatibility
0ce788a engine: move MockEngine behind opt-in mock feature
b21718a cli: run real commands against RealEngine and fold real-mods into mods
39aa523 ui: compile fixes for types v0.6
039dcb0 docs: document v0.6 contract, CLI commands, manifest cache, and warning cap
3f6f7b4 engine: refuse in-place Mods plans targeting a different Minecraft version
49f77c0 Merge branch 'feat/ui'
22603d7 providers: prefer world level.dat DataVersion over curated table on mismatch
1998110 ci: test default-feature engine and mock-gated tests explicitly
e42828a types: bump to 0.7.0 and add PlanRequest.server_remap
77ee5ee tests: add server_remap default to PlanRequest literals for types v0.7
6203a3a ui: compile fixes for types v0.7
4b45530 migrators: implement Xaero, Litematica, and Schematics migrators
ef5e5d6 Cargo.lock: record carryover-types 0.7.0
e8a2796 Merge branch 'main' into feat/backend
e29f380 backup: retry transient file access errors with bounded backoff
da195af engine: throttle progress events to 20 Hz with exact final totals
76f1af6 backup: avoid hashing payloads during snapshot listing
b92dfc8 backup: add append-only journal and directory cache for large plans
ef7726d engine: add ignored performance benchmarks for scale and memory
98e3b82 engine: add Stage 2.5 realistic fixture, edge-case, and canary tests
7d515c3 docs: add self-contained backend handoff (HANDOFF-BACKEND.md)
```

## 9. Takeover verification

| Linux command | Result |
|---|---|
| `cargo fmt && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace` | Formatting and strict Clippy passed. 133 tests passed. Workspace feature unification enabled `engine/mock` through the UI and ran its nine integration tests. |
| `cargo test --locked -p engine --no-default-features` | 41 tests passed with the mock target excluded. |
| `cargo test --locked -p engine --features mock` | 51 tests passed, including nine mock integration tests and the mock-only engine unit test. |

All three runs passed without test failures. The existing three engine
benchmarks stayed ignored in each run. The workspace also includes two
ignored UI screenshot tests requiring Wayland and Spectacle. The two
new filesystem link/unsafe-name fixtures use `cfg(unix)`. Windows and macOS
require native verification for link and reparse-point behavior, path
normalization, and the publication and locking cases described above.

## 10. Phase 3a and types v0.8

Phase 3a adds the v0.8 wire contract and read-only update checks,
analysis, configuration comparison and diagnostics. The exact approved
scope is in [v0.8](docs/contract-notes/v0.8.md). Prism launcher metadata
creation and Modrinth pack archives are deferred to
[v0.9](docs/contract-notes/v0.9.md).

- Snapshot listing reports the absolute destination game directory and
  new-instance flag for new manifests. Old manifests list with no
  destination summary. The temporary Prism round trip checks the created
  `.minecraft` path and Undo through the original registered parent.
- Modrinth v2 gets `version_types` with the batch update request. Release
  permits stable builds, Beta adds beta, and Alpha adds alpha. The fake
  service test has a beta newer than the available stable release.
- Analyze reports duplicate archive declarations, explicit client-only
  metadata for server destinations, required dependency IDs absent from
  compatible installed IDs and provided aliases, and unreadable jars.
- ConfigDiff caps inputs at 1 MiB, diff text at 2 MiB, and returned entries
  at 2,000. The text diff trims shared leading and trailing lines and
  emits one unified hunk. Binary bytes are represented as Differs.
  Thresholds, unreadable entries and links are explicit in the result.
- Diagnostics returns app version, OS, launcher counts and up to 100
  fixed command/outcome log records. The home directory is represented
  as `~`. The application-state log rotates at 64 KiB and keeps one
  previous file. Diagnostics excludes command arguments and raw errors.
  Fake engines use isolated fixtures and have file logging disabled.
- Resource and shader checks read local ZIP archives, use bounded SHA-512
  hashing, verify the provider project type, and report `Event::Updates`.
  Shader lookup covers the supported shader loader tags as a group.
  It does not infer which shader runtime the player will use. Checks
  do not download or apply pack updates.

### Release feature verification on feat/backend before Phase 3a

All three requested optimized builds completed. The no-dev CLI tree
showed `engine feature "default"`. The UI and workspace no-dev trees
showed `engine feature "mock"` through the UI's production dependency.
The UI release binary contained `MockEngine`, `mock-backup`, `oldmap`
and the demo Prism instance path. The CLI release binary had none of
these markers. The UI lane's `c8fc8ea` handles the production dependency
and demo mode in its own branch. The maintainer will rerun UI release
verification on the merged result.

Default `cargo test -p engine` at the restoration baseline ran 51
passing tests, including all nine mock integration tests. Its three
performance benchmarks remained ignored.

The v0.8 UI commit is limited to mechanical compile fixes. The authorized
frozen test literals were updated without changing existing assertions.
Checks used temporary fixtures and fake HTTP, and no live game folder
was modified.

Final Linux workspace check passed formatting, strict Clippy and tests
with 141 passed, 0 failed and 5 ignored.
