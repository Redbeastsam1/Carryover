# Stage 1 handoff • feat/backend

## Scope and contract

RealEngine accepts Execute, ListSnapshots and Undo through Engine::submit.
Real Plan returns an explicit unsupported error. Use hand-built plans between
two existing registered game roots and compute RealEngine::fingerprint on a
blocking worker before review. Only selection may change afterwards. Tests
inject a separate temporary Store with with_snapshot_store. Never exercise
writes on live game data. There are no real migrators or downloads.

Commit cd754ad contains only carryover-types 0.4.0. SnapshotInfo retains
id and name and adds created_at_unix_secs, completed_count, failed_count,
backup_bytes and written_bytes (all u64) and can_undo (bool).
Warning::SymlinkSkipped carries action_id (String) and relative_path (PathBuf).
Report.resolved_destinations is a BTreeMap<String, PathBuf> with a serde
default for older reports. Mock fixtures were updated separately. Merge
ed91a13 brings in 430304d with its original history. No UI patch was needed.

## Snapshot layout

The platform data base comes from directories::BaseDirs::data_dir().
The store contains a shared exclusive writer lock and one directory per run.

```text
<data>/carryover/snapshots/
  store.lock
  <lowercase hyphenated UUID v4>/
    manifest.json
    0.bak
    2.bak
```

Each .bak is the exact original destination file. Its decimal name is the
zero-based records index, so gaps are expected. Creation requires a fresh
directory. There is no automatic deletion. The manifest is pretty-printed
UTF-8 JSON. The following describes every field in the [schema](crates/backup/src/lib.rs).

| Field | Stored value |
|---|---|
| id, created_at_unix_secs | Directory ID and integer Unix time in seconds |
| fingerprint | Lowercase SHA-256 over the normalized plan, canonical roots, expanded records and link warnings before filtering selection |
| source_root, destination_root, destination_id | Absolute canonical path strings and registered destination ID |
| records | Ordered array of selected operations, expanded into one record per file or directory, excluding skips |
| completed, failed | Execution action ID strings and objects with action_id and reason |
| created_dirs | Relative directory strings created during execution and still tracked for cleanup |

Each record contains the following fields.

| Field | Stored value |
|---|---|
| action_id, kind | Original ID and one of copy, overwrite, copy_as, delete, create, write_file |
| destination | Resolved destination-relative path string with native separators |
| directory, existed_before | Booleans for directory and pre-existing entry |
| before, after | Object with sha256 (lowercase hex) and bytes (u64), or null for absence or a directory. After is the expected result |
| backup_file | Relative N.bak string for existing files, otherwise null |
| applied, undone | Booleans marking publication and subsequent rollback or restoration |

Source content and inline write payloads are excluded from JSON. The manifest
is published after all backups succeed and updated throughout execution and
undo. ListSnapshots uses destination_id as name, counts original results,
sums preimage and applied file sizes, and checks whether at least one pending
record currently passes restoration checks. A partial undo may still conflict.
Undo checks the registered destination, hashes and backups again, works in
reverse order and removes only tracked empty directories. Repeating a completed
undo returns an empty report. External changes are retained and reported.

## Execution and cancellation

Validation expands directories in sorted order and checks portable names.
Preflight checks both volumes for the sum of selected output and backup bytes
plus 8192 bytes per record and a margin of 10% or 1 MiB, whichever is larger.
This conservative check may reject some valid cross-volume plans.
Backup precedes Execute, then Verify and Report. The worker sends byte and
item progress. The report groups completed and failed action IDs. Any failures
end the stream with Error. Preflight and backup errors terminate directly.
Dropping the receiver during copy triggers cleanup and rollback of that action
when observed. Earlier actions remain undoable. Undo checks cancellation
between action groups. Use ListSnapshots after a disconnect.

CopyAs and KeepBoth number occupied targets before the extension. Skip policy
omits occupied targets including existing directory subtrees, except CopyAs.
Delete needs Overwrite policy and an existing regular file. Create makes a
directory. WriteFile uses inline bytes. Copy never moves source data.

## Game-running check

Execute checks both roots and undo checks the destination. Existing
session.lock and saves/*/session.lock files are opened for locking without
creation or truncation. The worker holds exclusive nonblocking file locks
and, on Unix, POSIX record locks for Java FileChannel interoperability.
Inspection, opening or locking errors emit GameRunning and refuse the operation.
Recursive copies omit session.lock and direct session.lock targets are reserved.
Missing locks, games starting later, custom world paths, noncooperating programs
and network filesystems limit detection. A permission error can cause a false
positive. Close the game before use.

## Safety coverage

See the [temporary filesystem tests](crates/backup/src/tests.rs) and
[engine channel tests](crates/engine/tests/stage1.rs).

| Rule | Tests |
|---|---|
| 1 Preserve sources | backup_overwrite_delete_and_repeat_undo, generated_tree_roundtrips |
| 2 Confine both roots | reject_traversal_and_foreign_roots, symlinks_escape_neither_root, undo_rejects_manifest_escape_and_invalid_id |
| 3 Skip nested links and warn | symlinks_escape_neither_root (Unix) |
| 4 Stage order and backup failure | stages_results_and_conflicted_undo, backup_failure_never_executes, changed_second_preimage_aborts_entire_backup |
| 5 Fingerprint, roots, space and locks | selection_skip_and_staleness, reject_traversal_and_foreign_roots, free_space_margin_and_busy_world, world_copy_leaves_session_locks_local |
| 6 Atomic verified copies and cleanup | corruption_and_continue_policy, drop_during_directory_copy_preserves_finished_action |
| 7 Preimages, CopyAs and conflict policy | backup_overwrite_delete_and_repeat_undo, copy_as_and_conflict_policy, changed_files_and_corrupt_backups_are_conflicts |
| 8 Selection and Skip | selection_skip_and_staleness |
| 9 Cancellation and recovery | drop_during_directory_copy_preserves_finished_action |
| 10 Continue or stop, verify all results | corruption_and_continue_policy, final_verification_reports_all_external_changes, stages_results_and_conflicted_undo |
| 11 Case and normalization collisions | portable_collisions_and_long_unicode_paths |
| 12 Unicode and paths over 260 characters | portable_collisions_and_long_unicode_paths |

The deterministic generated-tree test compares relative paths, empty directories
and file bytes after execution and undo. Run platform CI for Windows and macOS.
Local verification was on Linux.

## Residual risks

- Files are synced, rehashed and published beside the target using a unique
  .carryover-tmp-UUID name. New files use no-replace rename on Linux and macOS,
  or hard-link publication followed by temporary name removal elsewhere.
  Filesystems without that support can reject writes. Windows relies on
  canonicalized extended paths. Portable name checks can reject valid Unix names.
- Individual publication and manifest updates are separate operations. A crash
  or storage failure between them can require manual recovery. Interrupted backup
  directories without a manifest remain on disk and are omitted from listing.
- Treat app data as private and trusted. Backups are unencrypted and manifests
  are unauthenticated. Directory capabilities and hash checks reduce exposure,
  but concurrent hostile changes, mount aliases and edits between the last
  check and replacement or unlink remain risks. Keep other writers stopped.
- Restoration covers file bytes and tree shape. Permissions, timestamps,
  extended attributes and hard-link relationships are outside the guarantee.
  Unix temporary files use mode 0600. Repeated hashing, directory scans and
  manifest rewrites may be expensive on large trees.
