# Stage 1 contract decision

Stage 1 stopped before enabling writes. The existing Execute, Undo and ListSnapshots commands can stay. Three results do not fit the [v0.3 response types](../types/src/lib.rs) without overloading display names or stable action IDs.

- **ListSnapshots** returns only `SnapshotInfo { id, name }`. Add `created_at_unix_secs: u64`, `completed_count: u64`, `failed_count: u64`, `backup_bytes: u64`, `written_bytes: u64` and `can_undo: bool`. Undo must recheck the filesystem even when the list says it is possible.
- **Skipped symlinks** need a path-specific warning. Add `Warning::SymlinkSkipped { action_id: String, relative_path: PathBuf }` so the engine can skip links without following them and tell the caller exactly what was omitted.
- **CopyAs** can resolve to a different name at execution. Add `Report.resolved_destinations: BTreeMap<String, PathBuf>` keyed by the original action ID, with paths relative to the destination root. Keep `completed` as IDs and use `failed` for undo conflicts.

These additions reuse Event::Snapshots, Event::Warning and Event::Report. Adding fields and a warning variant requires coordinating the locked types, mock fixtures and affected callers. No contract or implementation edits were made.
