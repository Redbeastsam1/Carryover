# Carryover foundation handoff

13 December 2026 · Rust 2021 · Workspace version 0.1.0

Carryover is a native desktop project for updating Minecraft mods and migrating player data between Prism Launcher instances, vanilla Minecraft and ordinary folders. **This milestone runs entirely on mock data.** Both clients use the same engine API. No Minecraft installation, account, API key or real player data is needed.

## What shipped

| Component | Implementation |
|---|---|
| [Workspace](Cargo.toml) | Ten Cargo packages under `crates/*`, resolver 2, shared dependency versions, development debug info disabled. [Cargo.lock](Cargo.lock) records resolved versions. |
| [types](crates/types/src/lib.rs) | Package `carryover-types`. Serializable data contract, typed errors and round-trip tests. No I/O. |
| [engine](crates/engine/src/lib.rs) | Public `Engine` trait and stateless `MockEngine`. Discovery, mod statuses, plan generation, review validation, simulated progress, reporting and undo. |
| [cli](crates/cli/src/main.rs) | Package `cli`, binary `carryover`. Four subcommands and JSON plan exchange. |
| [ui](crates/ui/src/main.rs) | A 400 × 220 Slint window titled Carryover. Lists each instance’s name, Minecraft release and loader. |
| [migrators](crates/migrators/src/lib.rs) | Registry of ten implementations of `Migrator`. Each supplies a category ID. Default detection returns false, planning returns an empty plan and applying returns an explicit unavailable error. |
| [launchers](crates/launchers/src/lib.rs) | Prism, vanilla and folder detection functions return empty lists. |
| [scanner](crates/scanner/src/lib.rs) | Fabric, Quilt, Forge and NeoForge metadata readers return `None`. |
| [providers](crates/providers/src/lib.rs) | Async update lookup interface with Modrinth and CurseForge traits. No HTTP clients. |
| [resolver](crates/resolver/src/lib.rs) | Compatibility and dependency resolution trait. |
| [backup](crates/backup/src/lib.rs) | Snapshot and undo traits. No persistent backups. |

Each crate has its own Cargo manifest. The ten migrator modules are `worlds`, `servers`, `options`, `mod_configs`, `resource_packs`, `shader_packs`, `xaero`, `litematica`, `schematics` and `screenshots`. The contract also includes `mods` for the mod update workflow.

## Setup and local environment

The development machine ran Fedora Linux. Cargo, Rust and a native C toolchain were initially unavailable. I installed stable Rust for the current account using rustup, including rustfmt and Clippy. The installed Cargo version was 1.100.1. [rust-toolchain.toml](rust-toolchain.toml) tracks stable with a minimal profile and both components. [rustfmt.toml](rustfmt.toml) sets edition 2021.

System installation of the compiler was unavailable. I downloaded and extracted Fedora compiler, C library development, pkg-config and Fontconfig packages under `/tmp/carry-tools`. I adjusted the temporary linker and package metadata to use that location and the installed Fontconfig shared library. Dynamic Fontconfig loading had failed with Slint’s font dependency. These adjustments are local to the temporary tools. Separate build checks used `/tmp/carry-check`. Temporary downloads and logs may remain under `/tmp`.

For the current machine, while the temporary toolchain exists, start in the project root and run the following in Bash.

```bash
source "$HOME/.cargo/env"
source /tmp/carry-tools/env
cargo build --workspace
cargo run -p cli -- instances
cargo run -p ui
```

Temporary files may disappear after a reboot. For a durable setup, install stable Rust with Clippy and rustfmt, plus the native tools below. With system packages installed, omit the temporary environment script.

- Fedora — `gcc gcc-c++ pkgconf-pkg-config fontconfig-devel`
- Ubuntu — `build-essential pkg-config libfontconfig1-dev`
- A graphical desktop session is required to launch the UI.

## Try the mock workflow

The CLI printed these fixtures.

| ID | Name | Minecraft | Loader | Data version |
|---|---|---|---|---|
| prism | Survival | 1.20.1 | Fabric | 3465 |
| vanilla | Vanilla | 1.21.1 | Vanilla | 3955 |
| folder | 建築 | 1.21 | Quilt | 3953 |

```bash
cargo run -p cli -- instances
cargo run -p cli -- mods prism
cargo run -p cli -- plan --from prism --to vanilla --include worlds,options,xaero
cargo run -p cli -- run
```

The mod fixtures show an available Sodium update, current Lithium and incompatible Old Map. Vanilla returns an empty list. The status contract also supports unknown results.

Bare `run` generates and simulates its own demo plan. It does not remember a previous invocation. To review a specific plan, capture stdout as JSON. Warnings go to stderr. This Bash example uses a text editor and writes only a review file chosen by the operator.

```bash
review=$(mktemp)
cargo run -p cli -- plan --from vanilla --to prism --include worlds,options > "$review"
${EDITOR:-vi} "$review"
# After review, pass the complete JSON as one argument.
cargo run -p cli -- run --plan "$(cat "$review")"
```

Set the world action’s `selected` field to `false` to simulate copying only the settings. The following is actual mock plan output before editing.

```json
{
  "request": {
    "from": "vanilla",
    "to": "prism",
    "include": [
      "worlds",
      "options"
    ]
  },
  "actions": [
    {
      "id": "vanilla/prism/saves/Meadow",
      "kind": "copy",
      "source": ".minecraft/saves/Meadow",
      "destination": "PrismLauncher/instances/Survival/.minecraft/saves/Meadow",
      "category": "worlds",
      "size_bytes": 81000000,
      "selected": true
    },
    {
      "id": "vanilla/prism/options.txt",
      "kind": "overwrite",
      "source": ".minecraft/options.txt",
      "destination": "PrismLauncher/instances/Survival/.minecraft/options.txt",
      "category": "options",
      "size_bytes": 4200,
      "selected": true
    }
  ],
  "warnings": [
    {
      "downgrade": {
        "from": {
          "release": "1.21.1",
          "data_version": 3955
        },
        "to": {
          "release": "1.20.1",
          "data_version": 3465
        }
      }
    },
    {
      "destination_exists": {
        "action_id": "vanilla/prism/options.txt"
      }
    }
  ]
}
```

## Contract for the UI and backend

### Engine

```rust
pub trait Engine: Send + Sync {
    fn submit(&self, command: EngineCommand) -> Receiver<Event>;
}
```

Call `submit` inside a Tokio runtime. It immediately returns a dedicated bounded Tokio MPSC receiver with capacity 16. The mock spawns a task per command. Keep each receiver associated with its request and consume events asynchronously. Commands may run concurrently.

| EngineCommand | Result before the terminal event |
|---|---|
| `Instances` | `Instances(Vec<Instance>)` |
| `Mods { instance }` | `Mods(Vec<ModInfo>)` |
| `Plan(PlanRequest)` | Zero or more warning events followed by `PlanReady(Plan)` |
| `Execute(Plan)` | Backup, execution, per-action progress, verification and a report |
| `Undo { snapshot_id }` | Undo stage and a simulated report for the known fixture |

Each stream ends with either `Completed` or `Error(EngineError)`. Error variants cover unknown instances, identical endpoints, invalid plans, unknown snapshots and general failures. Progress carries `action_id`, `done`, `total` and a unit of bytes or items. The mock emits byte counts at the start, midpoint and end. Reports contain completed action IDs and an optional snapshot ID.

The Slint stub uses a worker thread with a single-thread Tokio runtime. A weak window handle posts instance rows back to the Slint event loop. The UI currently requests only instances. Plan review, progress, errors and undo controls are future UI work.

### Plan and review rules

```rust
pub struct Plan {
    pub request: PlanRequest,
    pub actions: Vec<Action>,
    pub warnings: Vec<Warning>,
}

pub struct Action {
    pub id: String,
    pub kind: ActionKind,
    pub source: PathBuf,
    pub destination: PathBuf,
    pub category: Category,
    pub size_bytes: u64,
    pub selected: bool,
}
```

1. **Detect and choose.** An instance carries an ID, display name, root path, launcher, loader and Minecraft version. `McVersion` stores a release string and optional integer data version. `PlanRequest` takes source and destination IDs and a list of categories.
2. **Plan.** Build a serializable dry run without touching Minecraft files. The mock compares known data versions to flag downgrades. Options and servers generate overwrite warnings. Mods and mod configurations start skipped with compatibility warnings.
3. **Review.** Warnings arrive as events and are retained in the plan. Display each once. Preserve IDs, action order, paths, metadata and warnings. Change only `selected` for non-skip actions. The mock regenerates the plan from the submitted request and checks it before emitting backup progress.
4. **Back up and execute.** The required order is backup, execute, verify. Only selected actions receive progress. Supported kinds are Copy, Overwrite, Rename, Skip and Create. Rename means copying under a new name while preserving the original. Real execution must stop if backup fails.
5. **Report and undo.** The mock returns the fixed snapshot ID `mock-backup`. It accepts that fixture for simulated undo without maintaining history. A real backend will need to validate current filesystem state and verify copied data before reporting success.

IDs are opaque to clients. Mock action IDs are deterministic for the same endpoints and fixture path. Serde uses snake_case enum names. Native paths remain `std::path::PathBuf`. JSON round trips cover Unicode Windows drive and UNC examples. Native names that cannot be represented as Unicode fail JSON serialization instead of being silently altered.

### Dependency choices

| Dependency | Reason |
|---|---|
| serde and serde_json | Shared serialization, CLI JSON exchange and round-trip tests |
| thiserror | Typed errors with display messages |
| Tokio | Runtime, event queues, tests and simulated delays |
| tracing | Engine diagnostics |
| clap | CLI command definitions and argument parsing |
| Slint | Native UI with winit and software rendering. The UI explicitly selects Slint language edition 1.19 to satisfy strict linting. |

## Verification

The following commands passed on Linux. The formatter, strict Clippy, tests, build and instance listing were rerun during this handoff.

```bash
cargo fmt
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo build --workspace
cargo run -p cli -- instances
```

| Automated test | Coverage |
|---|---|
| [wire_format](crates/types/src/lib.rs) | Serde round trips for plans, commands, Unicode paths, errors and progress |
| [discovery_and_errors](crates/engine/tests/mock.rs) | Three instances, available update and unknown instance |
| [review_and_execute](crates/engine/tests/mock.rs) | Stable plan, warning order, deselection, backup before execution, progress counts, verification, report and undo |
| [reject_modified_destination](crates/engine/tests/mock.rs) | Altered destination rejected before backup |

**Four tests passed.** I also exercised all four CLI commands. In a manual downgrade simulation, deselecting the world left only `options.txt` in progress and the report. I launched the Slint app on Wayland and confirmed the Carryover title and rendered window buffers, then closed the test process. This was a launch check, not a visual inspection of every row.

[GitHub Actions](.github/workflows/ci.yml) runs on pushes and pull requests with read-only repository permissions. It installs stable Rust, rustfmt and Clippy, adds Fontconfig development files on Ubuntu, and runs formatting checks, strict workspace Clippy and workspace tests on Ubuntu, Windows and macOS. The hosted matrix has not been run here. Native Windows and macOS behavior remains unverified.

## Collaboration and remaining scope

[AGENTS.md](AGENTS.md) defines the ownership boundaries. The backend agent owns engine, scanner, providers, resolver, migrators, backup and launchers. The UI agent owns only ui. Coordinate CLI and workspace edits with the maintainer. The shared types crate is locked. Stop and document a needed contract change before editing. Explicitly authorized contract edits belong in a small separate commit and must be called out in the PR description.

Keep changes focused, avoid unrelated formatting and explain new dependencies. Run the required checks from the workspace root before finishing.

```bash
cargo fmt && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace
```

[README.md](README.md) contains the shorter quick start and architecture guide. [.gitignore](.gitignore) excludes build output, common IDE folders and macOS metadata. The workspace was not a Git checkout at handoff, so no commits, branches or pull requests were created.

Real discovery, jar parsing, provider requests, dependency solving, mod downloads, data migration, backup storage, verification, recovery and the full UI remain outside this foundation. No real Minecraft files were read or changed.
