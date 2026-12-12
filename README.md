# Carryover

A Rust 2021 workspace for a Minecraft mod updater and data migration app.
This foundation runs entirely on fixtures. It never opens Minecraft folders,
contacts providers, creates backups or writes a plan to disk.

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

The CLI accepts instance IDs prism, vanilla and folder. Categories use snake_case:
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
- engine exposes Engine and MockEngine. Tokio drives asynchronous commands
  and bounded event queues. Tracing supplies optional diagnostics.
- ui uses Slint with winit and software rendering. A worker owns the runtime
  and posts results to Slint through a weak handle. cli uses clap for argument
  parsing and serde_json to exchange plans and display structured results.
- launchers, scanner, providers and resolver reserve interfaces for instance
  discovery, jar metadata, mod catalogs and dependency checks. migrators
  registers ten empty category implementations. backup defines snapshot
  and undo interfaces. None of these stubs perform real work.

## Command lifecycle

Call Engine::submit on a Tokio runtime. It returns a dedicated receiver
immediately. Drain it asynchronously until Completed or Error. Independent
commands can interleave, so keep each receiver with its request.

1. Detect instances and inspect mods. Choose source, destination and categories.
2. Submit Plan(PlanRequest). The dry run emits warnings and a PlanReady
   containing those same warnings for review. Display each warning once.
   Downgrades are flagged using known Minecraft data versions.
3. Keep action order and IDs intact. Toggle only selected on non-Skip actions.
   Submit `Execute { plan, continue_on_error }`. The mock rebuilds the fixture plan
   and rejects mismatches before backup. Real execution must revalidate
   filesystem state and fail closed if the backup fails.
4. Back up, execute selected copies, then verify. Progress is per action.
   CopyAs means copying under a new destination name. Never move or remove
   the source. Overwrites require a recoverable destination snapshot.
5. Read Report for completed IDs and the snapshot ID. Undo accepts the
   fixed mock-backup fixture. There is no persistent history or real recovery.

## Shared contract v0.2

[carryover-types 0.2.0](crates/types/src/lib.rs) changes the JSON format.
Regenerate earlier plans. The foundation handoff describes the original v0.1 API.
The Slint stub still lists instances only. The following capabilities are
available through the engine API even when there is no CLI or UI control.

- Construct `MockEngine::default()` once per session. Clones share settings.
  `GetSettings` and `SetSettings(Settings)` return `Event::Settings`.
  Optional source, destination and backup paths default to unset, as do
  the Modrinth and CurseForge keys. Use fake keys only. Debug output omits
  keys, but serialized settings contain them. Nothing persists after exit.
- `CheckModUpdates { instance, target_version }` returns `Event::Mods`.
  `NoBuildForTarget { alternatives }` lists alternative project IDs.
  Checking never installs anything. Include `Category::Mods` when planning
  to preview a mock Sodium download for a supported Fabric or Quilt target.
- `PlanRequest.to` accepts `Destination::Existing(id)` or
  `Destination::NewInstance { name, version, loader, launcher }`.
  An explicit `target_version` overrides the destination version for mod
  checks and downgrade warnings. The mock treats servers and options in
  existing destinations as conflicts. Choose Overwrite, Skip or KeepBoth.
  KeepBoth emits CopyAs with a distinct destination.
- `Download` carries a project ID, version ID, SHA and URL. Mock values are
  placeholders. `WriteFile` carries bytes. Delete is destination-only.
  Delete, WriteFile and the GameRunning warning are contract definitions
  only. The mock never deletes, writes, downloads or probes running games.
- Preserve the opaque `fingerprint` and every immutable field. The engine
  rebuilds the canonical preview, including the request and instance data,
  and validates it before backup. A mismatch returns InvalidPlan. The mock
  fingerprint is local to the build and is unsuitable for authentication.
- Drop the event receiver to cancel. An action already in progress finishes,
  then execution stops before the next selected action. The dropped receiver
  cannot deliver a report or terminal event.
- By default execution stops on the first failed action. Use
  `carryover run --continue-on-error` to attempt later actions. Both modes
  verify completed actions and report failures as action ID and reason.
  Check `Report.failed` even when the stream ends in Completed. Tests can
  inject a failure using `MockEngine::failing_action(id)`.
- `ListSnapshots` returns `Event::Snapshots` with the fixed undo fixture.
  Settings, downloads, snapshots and recovery remain simulations.
