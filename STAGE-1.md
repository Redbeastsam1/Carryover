# Stage 1 handoff • feat/backend

> Historical handoff. See [Stage 2](STAGE-2.md) for v0.5 events, real mod planning and downloads.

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
| state | planned, pending, applied or undone |

Source content and inline write payloads are excluded from JSON. The manifest
is published after all backups succeed and updated throughout execution and
undo. ListSnapshots uses destination_id as name, counts original results,
sums preimage and applied file sizes, and checks whether at least one outstanding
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
end the stream with Error. Backup errors after allocation include a report before Error.
Dropping the receiver during copy triggers cleanup and rollback of that action
when observed. Earlier actions remain undoable. Undo checks cancellation
between action groups. Use ListSnapshots after a disconnect.

CopyAs and KeepBoth number occupied targets before the extension. Skip policy
omits occupied targets including existing directory subtrees, except CopyAs.
Delete needs Overwrite policy and an existing regular file. Create makes a
directory. WriteFile uses inline bytes. Copy never moves source data.

## RealEngine filesystem event sequences

Read each row from left to right. Backup, Execute, Verify and Undo denote
`Event::Stage` values. P* means zero or more `Event::Progress` events for the
indicated actions. W* means zero or more `Warning::SymlinkSkipped` events.
Completed and Error are terminal. Keep draining the same receiver after Report.

| Case | Events in order |
|---|---|
| Execute succeeds | W* → Backup → Execute → P* → Verify → Report → Completed |
| Action fails, continue_on_error true | W* → Backup → Execute → P* including later attempts → Verify → Report → Error |
| Action fails, continue_on_error false | W* → Backup → Execute → P* through first failure → Verify → Report → Error |
| Cancellation by receiver drop | Any observed prefix → receiver dropped. No further events can be received |
| Invalid plan or ordinary preflight refusal | Error |
| GameRunning refusal on execute or undo | Warning(GameRunning) → Error |
| Backup fails before directory allocation | W* → Backup → Error |
| Backup fails after directory allocation | W* → Backup → Report → Error |
| Fatal I/O after backup | W* → Backup → Execute → P* → Verify if reached → Report → Error |
| Undo succeeds | Undo → P* → Verify → Report → Completed |
| Undo has conflicts | Undo → P* for restored records only → Verify → Report → Error |
| Repeated fully completed undo | Undo → Verify → Report with empty completed and failed lists → Completed |

Once Execute creates a snapshot directory, it emits exactly one Report with
the ID before either terminal event on a connected stream. Report.failed
lists action failures. A store-level error may have no associated action, so
inspect Error even if that list is empty. An ID alone does not guarantee
recoverability. Check ListSnapshots and can_undo before offering recovery.
Fatal errors stop work regardless of continue_on_error. Final verification
checks all applied records. Undo opens an existing snapshot and can fail before
Undo starts (Error only) or terminate on a store error during Undo (Error after
the progress so far). The guarantee covers runs that create a snapshot.

During copies each streamed block emits byte progress. Intermediate records
emit item progress. Each successful action ends with byte and item totals.
Undo emits byte then item progress per restored record. Failed attempts can
emit partial progress. Cancellation unwinds the in-flight copy when observed.
Use a fresh ListSnapshots request after the worker releases the store lock.
A process crash cannot deliver events. The [recovery rules](#manifest-recovery)
explain which changes undo can recover.

## Manifest recovery

| State | Meaning and undo behavior |
|---|---|
| planned | Backed up or ready. No file publication was attempted or an ordinary failure was rolled back before publication. Ignore on undo |
| pending | Persisted before file publication or unlink. Undo requires the expected after SHA-256 and byte count, or absence for a delete. Mismatch leaves the current file alone and reports a conflict |
| applied | Publication returned successfully. Undo verifies the same after condition and any backup before restoring |
| undone | Restoration or rollback verified. Future undo skips this record |

Directories go directly from planned to applied. Each file intent includes the
action ID, relative target, expected after digest and preimage reference.
Matching pending records are eligible for can_undo. An interrupted action does
not retroactively appear in completed or written_bytes before recovery.
The original applied/undone boolean format is read as planned, applied or
undone. Old unmarked writes cannot be inferred safely.

Store inventory emits a tracing warning with interrupted_count when UUID
directories lack manifest.json. They stay on disk and are excluded from
ListSnapshots. A concurrent list may see a backup still being assembled.
Configure a tracing subscriber to display the warning.

The [channel tests](crates/engine/tests/stage1.rs) cover both failure modes,
backup allocation boundaries, busy games, cancellation and undo sequences.
The [backup tests](crates/backup/src/tests.rs) inject an unwind after publication
before marking an overwrite, new file or deletion, reopen the store and exercise
both matching and externally changed targets. They also cover old manifests
and preservation of interrupted directories.

## Platform audit

| Operation | Linux and macOS | Windows |
|---|---|---|
| New name and overwrite | No-replace rename via rustix (macOS RENAME_EXCL). Replace via directory-relative rename | New files use hard-link publication and temporary name cleanup. Overwrites use rename. Filesystems without hard links can refuse new files |
| Session lock | Exclusive file lock on both platforms plus a POSIX record lock on Linux. java_style_lock_blocks_a_second_process checks Java interoperability | Standard exclusive file lock. free_space_margin_and_busy_world exercises contention. No POSIX call |
| Links | Unix symlink fixtures check source, destination and recursive skips | Reject reparse points including roots. windows_directory_links_and_separator_aliases tests symlinks when the account has creation privilege. Junctions and other reparse types lack direct fixtures |
| Access permissions | Unix mode 0600 checked by fresh_publication_is_private_and_leaves_one_name | Inherited directory ACLs. No private-mode guarantee or explicit ACL preservation |
| Path handling | Portable collision checks include normalization and case. macOS volume behavior needs native validation | Normalize separators for collision keys. Canonical roots and long Unicode paths need native validation |

Only Linux was run locally. Native Windows and macOS publication, replacement,
locking, permissions, link behavior and long paths remain unverified locally.
The three-OS CI matrix runs portable tests plus applicable platform fixtures.
Actual Minecraft/Java locks and network volumes were not tested. Unix-only
tests use cfg(unix), including the post-allocation warning backpressure fixture.

## Game-running check

Execute checks both roots and undo checks the destination. Existing
session.lock and saves/*/session.lock files are opened for locking without
creation or truncation. The worker holds exclusive nonblocking file locks
and, on Linux, POSIX record locks for Java FileChannel interoperability.
macOS checks both lock types together, so requesting both would block the worker on its own lock.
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
- Pending intent covers process interruption during file publication. Power loss,
  directory creation, temporary files and interruption during undo can still
  require manual recovery. Directory entries are not fsynced. Interrupted backup
  directories without a manifest remain on disk and are omitted from listing.
- Treat app data as private and trusted. Backups are unencrypted and manifests
  are unauthenticated. Directory capabilities and hash checks reduce exposure,
  but concurrent hostile changes, mount aliases and edits between the last
  check and replacement or unlink remain risks. Keep other writers stopped.
- Restoration covers file bytes and tree shape. Permissions, timestamps,
  extended attributes and hard-link relationships are outside the guarantee.
  Unix temporary files use mode 0600. Repeated hashing, directory scans and
  manifest rewrites may be expensive on large trees.
