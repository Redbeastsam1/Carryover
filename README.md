# Carryover

A Rust 2021 workspace for a Minecraft mod updater and data migration app.
Use `carryover mods` for read-only checks of installed jars against Modrinth
and `carryover versions` for cached Mojang release/snapshot listing.
RealEngine can plan and apply mod updates, detect categories, list snapshots
and undo changes.
Real plans can combine worlds, servers, options, mod configs, resource packs,
shader packs, screenshots and mods in one snapshot. In-place updates remain
mods-only. See the [Stage 3 handoff](STAGE-3.md) for rules and limits and the
[Stage 1 handoff](STAGE-1.md) for snapshot storage.

## Run locally

Use stable Rust with a native linker. On Fedora install gcc, gcc-c++,
pkgconf-pkg-config and fontconfig-devel. On Ubuntu install build-essential,
pkg-config and libfontconfig1-dev. The Slint window requires a desktop session.

```sh
cargo build --workspace
cargo test --workspace
cargo run -p carryover-cli -- instances
cargo run -p carryover-cli -- versions
cargo run -p carryover-cli -- mods <instance-id>
cargo run -p carryover-cli -- plan --from <source-id> --to <target-id> --include worlds,options
cargo run -p carryover-cli -- run --plan '<json>'
cargo run -p ui
```

For a live check of a specific folder, supply the game directory containing `mods/`.
The client sends hashes and loader/version filters to Modrinth. Files stay local.
Omit `--target` to check against `--mc`.

```sh
cargo run -p carryover-cli -- mods --path "/path/to/game" --loader fabric --mc 1.20.1 --target 1.21.1
```

The CLI runs all commands (`instances`, `versions`, `mods`, `plan`, `run`) against
`RealEngine` (`launchers::discover()`). Categories use snake_case:
worlds, servers, options, mod_configs, resource_packs, shader_packs, xaero,
litematica, schematics, screenshots and mods. The CLI package is carryover-cli and the
binary remains carryover. For execution, capture `plan` stdout, review the JSON
and set `selected` to false on unwanted actions. Supply the entire edited JSON as
one argument to `carryover run --plan '<json>'`. Warnings go to stderr.

## Architecture

- crates/types (package carryover-types) defines the serde contract with
  thiserror for typed errors. It has no I/O. Paths stay as std PathBuf.
  JSON supports Unicode including Windows paths. Unrepresentable native
  names fail serialization instead of being silently changed.
- engine exposes `Engine` and `RealEngine`, with `MockEngine` gated behind the
  opt-in `mock` Cargo feature (off by default). Tokio drives asynchronous commands
  and bounded event queues. Tracing supplies optional diagnostics.
- ui uses Slint with winit and software rendering. A worker owns the runtime
  and posts results to Slint through a weak handle. cli uses clap for argument
  parsing and serde_json to exchange plans and display structured results.
- `RealEngine::new(launchers::discover())?` registers detected Prism and vanilla
  instances. The scanner reads metadata and hashes in place. The provider
  checks installed and compatible versions in batches. See the
  [backend handoff](CARRYOVER-BACKEND.md) for scan limits and live checks.
- Resolver and migrators remain stubs. The backup crate handles validation, snapshots, execution and undo on blocking workers.

## Command lifecycle

Call Engine::submit on a Tokio runtime. It returns a dedicated receiver
immediately. Drain it asynchronously until Completed or Error. Independent
commands can interleave, so keep each receiver with its request.

1. Detect instances and inspect mods. Choose source, destination and categories.
2. Submit Plan(PlanRequest). The dry run emits warnings and a PlanReady
   containing those same warnings for review. Display each warning once.
   The mock flags downgrades using known Minecraft data versions.
3. Keep action order and IDs intact. Toggle only selected on non-Skip actions.
   Submit `Execute { plan, continue_on_error }`. The mock rebuilds the fixture plan
   and rejects mismatches before backup. For RealEngine, use existing registered roots and relative action paths.
   Preserve the fingerprint supplied by PlanReady. The fingerprint helper is for trusted hand-built test plans.
   Execute rechecks filesystem state and aborts if backup fails.
4. Back up, execute selected copies, then verify. Progress is per action.
   CopyAs preserves the original. A paired retirement can remove a backed-up
   destination jar only after its replacement is live and verified.
5. Read Report for completed IDs and the snapshot ID. RealEngine emits Error after
   a report with failures. ListSnapshots returns persistent summaries.
   Undo restores unchanged files and reports conflicts. MockEngine simulates recovery.

## RealEngine filesystem event sequences

Read each row from left to right. Backup, Execute, Verify and Undo denote
`Event::Stage` values. P* means zero or more `Event::Progress` events for the
indicated actions. W* means zero or more `Warning::SymlinkSkipped` events.
Completed and Error are terminal. Keep draining the same receiver after Report.

| Case | Events in order |
|---|---|
| Execute succeeds | Started → W* → Backup → Execute → P* → Verify → Report → Completed |
| Action fails, continue_on_error true | Started → W* → Backup → Execute → P* including later attempts → Verify → Report → Error |
| Action fails, continue_on_error false | Started → W* → Backup → Execute → P* through first failure → Verify → Report → Error |
| Explicit Execute cancellation | Started → W* → Backup → Execute → P* through current action → Verify → Report → Error(cancelled) |
| Explicit Undo cancellation | Started → Undo → P* through current action → Verify → Report → Error(cancelled) |
| Cancel command | Completed for an active ID, Error for an unknown ID |
| DeleteSnapshot | Completed on removal, Error on refusal or failure |
| Real plan | Warning* → PlanReady → Completed, or Error |
| Cancellation by receiver drop | Any observed prefix → receiver dropped. No further events can be received |
| Invalid plan or ordinary preflight refusal | Started → Error |
| GameRunning refusal on execute or undo | Started → Warning(GameRunning) → Error |
| Backup fails before directory allocation | Started → W* → Backup → Error |
| Backup fails after directory allocation | Started → W* → Backup → Report → Error |
| Fatal I/O after backup | Started → W* → Backup → Execute → P* → Verify if reached → Report → Error |
| Undo succeeds | Started → Undo → P* → Verify → Report → Completed |
| Undo has conflicts | Started → Undo → P* for restored records only → Verify → Report → Error |
| Repeated fully completed undo | Started → Undo → Verify → Report with empty completed and failed lists → Completed |

Started is first on Execute and Undo, even for invalid inputs (zero totals
when validation cannot compute them). It supplies operation_id, total_actions
and total_bytes. Progress.bytes_done is cumulative across the operation.
Cancel with that ID receives Completed on its own stream. The original stream
stops at an action boundary, verifies, emits Report and ends with Error
(cancelled). Keep the receiver open. Dropping it remains a fallback.
DeleteSnapshot defaults force to false. Outstanding changes including conflicts
block removal unless explicitly confirmed with force. Success emits Completed.
Failures carry FailureKind (Failed, VerificationFailed or UndoConflict).

Once Execute creates a snapshot directory, it emits exactly one Report with
the ID before either terminal event on a connected stream. Report.failed
lists action failures. A store-level error may have no associated action, so
inspect Error even if that list is empty. An ID alone does not guarantee
recoverability. Check ListSnapshots and can_undo before offering recovery.
Fatal errors stop work regardless of continue_on_error. Final verification
checks all applied records. Undo opens an existing snapshot and can fail before
Undo starts (Started → Error) or terminate on a store error during Undo (Error after
the progress so far). The guarantee covers runs that create a snapshot.

During copies each streamed block emits byte progress. Intermediate records
emit item progress. Each successful action ends with byte and item totals.
Undo emits byte then item progress per restored record. Failed attempts can
emit partial progress. Cancellation unwinds the in-flight copy when observed.
Use a fresh ListSnapshots request after the worker releases the store lock.
A process crash cannot deliver events. The [recovery rules](STAGE-1.md#manifest-recovery)
explain which changes undo can recover.

## Shared contract v0.6

[carryover-types 0.6.0](crates/types/src/lib.rs) preserves v0.5 JSON compatibility
with serde defaults and adds:

- `EngineCommand::ListMinecraftVersions` returns `Event::MinecraftVersions(Vec<MinecraftVersionInfo>)`
  (`McVersion` plus `VersionKind::Release` / `VersionKind::Snapshot`). `RealEngine`
  fetches Mojang's official `version_manifest_v2.json` from `piston-meta.mojang.com`
  (HTTPS only, no redirects, 30s timeout, 16 MiB cap), caches it on disk with a
  24-hour TTL, works offline from cache, and falls back to known instance versions.
  Verified `DataVersion`s come from the curated release table and the user's own
  `saves/*/level.dat` (`Data.Version.Name -> DataVersion`); unverified releases remain `None`.
- `EngineCommand::Detect { instance }` returns `Event::Detected(Vec<DetectedCategory>)`
  with per-category `entries`, `files` and `bytes` counts; categories with nothing
  found are omitted.
- `Warning::ReviewCompatibility` gains `entry: Option<String>` (serde default `None`)
  identifying the world folder name, config path relative to `config/`, option file,
  or mod archive name. Per-entry warnings are capped at `50` per category, with one
  category-level `entry: None` warning emitted for any remaining entries.

The foundation handoff describes the original v0.1 API. The following capabilities are
available through the engine API even when there is no CLI or UI control.

- Construct `MockEngine::default()` once per session. Clones share settings.
  `GetSettings` and `SetSettings(Settings)` return `Event::Settings`.
  Optional source, destination and backup paths default to unset, as do
  the Modrinth and CurseForge keys. Use fake keys only. Debug output omits
  keys, but serialized settings contain them. Nothing persists after exit.
- `CheckModUpdates { instance, target_version }` returns `Event::Mods`.
  Each row includes its installed `file_name` and optional `project_id` and
  `installed_version_id`. `Loader::Unknown` means detection was inconclusive.
  `Unreadable { reason }` explains a local failure. `Unknown` means the
  archive was readable but the update status could not be determined.
  `Available` includes the target version, version ID, primary file name,
  download URL and SHA-512. `NoBuildForTarget` carries structured alternatives
  with project ID, title and optional URL. Live alternative discovery is out of scope.
  Checking never installs anything. Real mod plans use the target loader
  and version. For an in-place update set Existing to the source ID. For
  NewInstance supply an existing dedicated directory through
  `RealEngine::with_new_instance_parent`. Use that registration for undo too.
  Required projects missing from the installed set yield MissingDependency.
  Download URLs must use HTTPS on cdn.modrinth.com. The executor rejects
  redirects and verifies size and SHA-512 before publication.
- With `Category::Mods`, `PlanRequest.mod_selection` is optional. Null or
  missing means all eligible updates, and an empty array means none.
  Match both installed filename and project ID, for example
  `[{"file_name":"sodium.jar","project_id":"sodium"}]` in the mock.
  Choose before planning. Regenerate the plan when the selection changes.
- `PlanRequest.to` accepts `Destination::Existing(id)` or
  `Destination::NewInstance { name, version, loader, launcher }`.
  An explicit `target_version` overrides the destination version for mod
  checks and downgrade warnings. The mock treats servers and options in
  existing destinations as conflicts. Choose Overwrite, Skip or KeepBoth.
  KeepBoth chooses a distinct destination for non-mod data. Mod jars use backed-up replacement instead.
- `Download` carries a project ID, version ID, SHA and URL. Mock values are
  placeholders. `WriteFile` carries bytes. Delete is destination-only.
  Real execution supports both file operations. The mock never deletes, writes, downloads or probes running games.
- Preserve the opaque `fingerprint` and every immutable field. The engine
  rebuilds the canonical preview, including the request and instance data,
  and validates it before backup. A mismatch returns InvalidPlan. The mock
  fingerprint is local to the build and is unsuitable for authentication.
- Use Cancel to retain the report. Dropping the event receiver also cancels. Real execution rolls back the unfinished action.
  Mock execution stops at the next action boundary. The dropped receiver
  cannot deliver a report or terminal event.
- By default execution stops on the first failed action. Use
  `carryover run --continue-on-error` to attempt later actions. Both modes
  verify completed actions and report failures as action ID and reason.
  Check `Report.failed` even when the stream ends in Completed. Tests can
  inject a failure using `MockEngine::failing_action(id)`.
- `ListSnapshots` returns `Event::Snapshots` with snapshot time, action counts,
  backup and write sizes, and a current undo availability check. MockEngine
  supplies a fixed fixture. `Warning::SymlinkSkipped` identifies a skipped link
  by action ID and source-relative path. `Report.resolved_destinations` maps
  action IDs to actual destination-relative paths, including CopyAs names.
  Reports saved before v0.4 deserialize with an empty map.

### Mod action pairing

For an in-place plan (same source and destination instance, only
`Category::Mods`, `ConflictPolicy::Overwrite`), use the original action order.

- When a Download changes the filename, exactly one Mods Delete immediately
  follows it. Its destination equals the Download's source path. For example,
  `mod:old.jar` pairs with `retire:old.jar`. Both ID suffixes preserve the
  exact local filename, including case and extension.
- A same-path Download stands alone. The executor backs up the existing jar
  before replacing it.
- Excluding a mod via `mod_selection` omits both actions. During review, the UI
  must toggle both `selected` flags together. Unticking both skips the pair.
  Leaving Delete ticked with Download unticked rejects the entire run in
  preflight with an `orphaned Delete` error naming the action, even with
  `continue_on_error`. No backup or file changes occur.

**Cross-instance migrations can contain a paired Delete.**
The same ID suffix identifies the incoming source jar. Its
paired Delete can follow a Copy or Download and targets the previous
destination jar identified by the same declared mod ID. KeepBoth becomes
Overwrite for mod jars only, with backup before replacement. Skip preserves
conflicting jars. Ambiguous multiple older destination matches stop planning.

Each jar download gets 60 seconds plus one second per advertised MiB rounded up, including retries. The cap is 256 MiB. Unknown sizes get the full 316 seconds.
