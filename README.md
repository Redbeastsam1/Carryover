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
cargo run -p cli -- instances
cargo run -p cli -- mods prism
cargo run -p cli -- plan --from prism --to vanilla --include worlds,options,xaero
cargo run -p cli -- run
cargo run -p ui
```

The CLI accepts instance IDs prism, vanilla and folder. Categories use snake_case:
worlds, servers, options, mod_configs, resource_packs, shader_packs, xaero,
litematica, schematics, screenshots and mods. Mod and mod config actions are
skipped pending compatibility review. Bare run simulates a built-in demo.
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
   Submit Execute with the reviewed Plan. The mock rebuilds the fixture plan
   and rejects mismatches before backup. Real execution must revalidate
   filesystem state and fail closed if the backup fails.
4. Back up, execute selected copies, then verify. Progress is per action.
   Rename means copying under a new destination name. Never move or remove
   the source. Overwrites require a recoverable destination snapshot.
5. Read Report for completed IDs and the snapshot ID. Undo accepts the
   fixed mock-backup fixture. There is no persistent history or real recovery.
