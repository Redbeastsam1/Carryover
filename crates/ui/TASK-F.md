# Task F — Remember settings between runs

Carryover now restores the user's theme, data source, manually added folders, loader and Minecraft version confirmations, and acceptance of the Modrinth hash notice. Each saved folder includes its path, display name, loader and Minecraft version.

## Storage and recovery

- The UI stores `carryover/settings.json` under the OS configuration directory. Linux uses `$XDG_CONFIG_HOME` or, by default, `~/.config`.
- The [preferences module](src/controller/preferences.rs) saves only the fields above and folder identifiers. The schema excludes API keys and tokens. Paths retain their original encoding.
- The UI skips unchanged saves. For changes, it writes and syncs a temporary file in the same directory, then atomically replaces the settings file.
- Missing, unreadable or invalid files trigger a dismissible notice. Carryover starts with System theme, Demo data, no saved folders or confirmations, and no recorded hash consent. Loading defaults leaves the original file untouched.
- **Reset settings** requires confirmation. It deletes only the preferences file and restores defaults. Minecraft files and backup snapshots remain untouched.

## Missing folders

Home shows **Folder not found** beside unavailable manual folders. Users can remove the saved link. The engine excludes missing folders from discovery, and **Rescan** picks them up again if they return.

## Scope and dependencies

Real-folder migration, Undo and mod installation remain disabled. Read-only mod checks still use the existing consent flow.

Changes stayed within `crates/ui` except for the approved Cargo-generated UI dependency entries in `Cargo.lock`. No package versions changed. All four dependencies were already in the workspace dependency graph.

| Dependency | Purpose |
| --- | --- |
| `directories` | Locate the OS configuration directory |
| `serde` and `serde_json` | Read and write the typed JSON preferences |
| `tempfile` | Create same-directory temporary files and isolate test data |

## Verification

Formatting, workspace Clippy with warnings denied, the locked UI build and the CLI instances smoke test passed. The workspace suite passed 67 tests, including 20 UI tests. The opt-in Wayland screenshot test was skipped.

Tests covered settings round trips, unchanged saves, corrupt and unreadable files, non-Unicode paths, folder disappearance and recovery, removal across restarts, and reset preserving neighboring files. A native startup check with an isolated home and configuration directory confirmed Dark mode, My folders and the missing-folder badge.

## Implementation commits on `feat/ui`

| Commit | Change |
| --- | --- |
| `ff1e68b` | Cargo.lock: record ui dependencies |
| `e65e56a` | Save preferences atomically and confirm reset |
| `b700c98` | Keep missing folders removable and test settings across restarts |
