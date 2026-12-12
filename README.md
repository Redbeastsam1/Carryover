# Carryover

A Rust 2021 workspace for a Minecraft mod updater and data migration app.
Use `real-mods` for read-only checks of installed jars against Modrinth.
RealEngine can execute hand-built plans, list snapshots and undo changes.
Real plan generation, migrators and mod downloads remain out of scope.
See the [Stage 1 handoff](STAGE-1.md) before using the filesystem API.

## Run locally

Use stable Rust with a native linker. On Fedora install gcc, gcc-c++,
pkgconf-pkg-config and fontconfig-devel. On Ubuntu install build-essential,
pkg-config and libfontconfig1-dev. The Slint window requires a desktop session.

```sh
cargo build --workspace
cargo test --workspace
cargo run -p carryover-cli -- instances
cargo run -p carryover-cli -- mods prism
cargo run -p carryover-cli -- plan --from prism --to vanilla --include worlds,options,xaero
cargo run -p carryover-cli -- run
cargo run -p ui
```

For a live check, supply the game directory containing `mods/`. The client
sends hashes and loader/version filters to Modrinth. Files stay local.
Omit `--target` to check against `--mc`.

```sh
cargo run -p carryover-cli -- real-mods --path "/path/to/game" --loader fabric --mc 1.20.1 --target 1.21.1
```

The mock CLI accepts instance IDs prism, vanilla and folder. Categories use snake_case:
worlds, servers, options, mod_configs, resource_packs, shader_packs, xaero,
litematica, schematics, screenshots and mods. The CLI package is carryover-cli and the
binary remains carryover. CLI planning selects an existing instance, its
version and the Overwrite conflict policy. Bare run simulates a built-in demo.
For a custom simulation, capture stdout, review the JSON and set selected
to false on unwanted actions. Supply the entire edited JSON as one argument
to `carryover run --plan '<json>'`. Warnings go to stderr.

## Architecture

- crates/types (package carryover-types) defines the serde contract with
  thiserror for typed errors. It has no I/O. Paths stay as std PathBuf.
  JSON supports Unicode including Windows paths. Unrepresentable native
  names fail serialization instead of being silently changed.
- engine exposes Engine, RealEngine and MockEngine. Tokio drives asynchronous commands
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
2. In MockEngine, submit Plan(PlanRequest). The dry run emits warnings and a PlanReady
   containing those same warnings for review. Display each warning once.
   Downgrades are flagged using known Minecraft data versions.
3. Keep action order and IDs intact. Toggle only selected on non-Skip actions.
   Submit `Execute { plan, continue_on_error }`. The mock rebuilds the fixture plan
   and rejects mismatches before backup. For RealEngine, use existing registered roots and relative action paths.
   Set `plan.fingerprint = engine.fingerprint(&plan)?` before review.
   Execute rechecks filesystem state and aborts if backup fails.
4. Back up, execute selected copies, then verify. Progress is per action.
   CopyAs means copying under a new destination name. Never move or remove
   the source. Overwrites require a recoverable destination snapshot.
5. Read Report for completed IDs and the snapshot ID. RealEngine emits Error after
   a report with failures. ListSnapshots returns persistent summaries.
   Undo restores unchanged files and reports conflicts. MockEngine simulates recovery.

## Shared contract v0.4

[carryover-types 0.4.0](crates/types/src/lib.rs) changes the JSON format.
Regenerate earlier plans. The foundation handoff describes the original v0.1 API.
The following capabilities are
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
  Checking never installs anything. Include `Category::Mods` when planning
  to preview a mock Sodium download for a supported Fabric or Quilt target.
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
  KeepBoth emits CopyAs with a distinct destination.
- `Download` carries a project ID, version ID, SHA and URL. Mock values are
  placeholders. `WriteFile` carries bytes. Delete is destination-only.
  Real execution supports both file operations. The mock never deletes, writes, downloads or probes running games.
- Preserve the opaque `fingerprint` and every immutable field. The engine
  rebuilds the canonical preview, including the request and instance data,
  and validates it before backup. A mismatch returns InvalidPlan. The mock
  fingerprint is local to the build and is unsuitable for authentication.
- Drop the event receiver to cancel. Real execution rolls back the unfinished action.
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
