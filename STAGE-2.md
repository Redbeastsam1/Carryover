# Carryover Stage 2 handoff

> Historical reference. [Stage 3](STAGE-3.md) updates the category, conflict, timeout and retirement rules.

Branch `feat/backend`. The isolated types commit is `7c02336`. The approved
merge of main is `ad2c44a`. Commit `4448c2f` contains only the five UI lines
needed to compile v0.5. No further shared contract or UI changes are required.

## Contract v0.5.0

- FailedAction.kind is FailureKind::Failed, VerificationFailed or UndoConflict.
  Old failures default to Failed. Event::Progress.bytes_done defaults to zero
  for old events. The units and per-action done and total fields remain.
- Event::Started includes a string operation_id, total_actions and total_bytes.
  IDs are process-local. Cancel goes to the same engine that started the work.
  Keep reading the original receiver. MockEngine simulates the lifecycle in memory.
- DeleteSnapshot takes snapshot_id and force. Omitted force defaults to false.
  The real store requires a canonical UUID, an exclusive store lock and a
  directory under the store. Ordinary deletion refuses outstanding pending
  or applied records, including conflicts. Force requires user confirmation
  by the caller and can remove incomplete snapshots. It only removes the
  named snapshot directory. Deletion is irreversible.
- Warning::MissingDependency identifies the mod name and missing dependency.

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
| Real mod plan | Warning* → PlanReady → Completed, or Error |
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


## Planner rules

1. Only a request with exactly one category, Mods, enters the real planner.
   Other categories return the existing not-implemented error. Plan is
   read-only. It scans the source again and performs both Modrinth batch
   lookups with the requested target version or the destination version.
   The target loader is used when known, otherwise the source loader is used.
2. None selects all rows, an empty list selects none, and a populated list
   matches both the installed filename and project ID. Each jar is planned
   once even if it has multiple metadata rows. Unidentified jars cannot match
   an explicit project selection. Action IDs are derived from the local name.
3. Migration copies Current jars and downloads Available primary files.
   Unreadable, unknown, incompatible and unavailable builds produce an
   unselected Skip with the filename and a ReviewCompatibility warning.
   That existing warning identifies the category only. Consult the check
   results for individual reasons. Warnings also appear in PlanReady.
4. Existing with the source ID means in-place. Current needs no work. A
   changed filename produces a Download and a separately selected Delete.
   A same-name update uses one backed-up atomic replacement under Overwrite.
   Deleting the old path afterward would remove the new build.
5. Conflicting destinations generate DestinationExists. Skip retains the
   existing file. KeepBoth picks a numbered filename and reports its path.
   Overwrite requires a verified backup. If a Download is unticked, its
   paired deletion is suppressed. If only Delete is unticked, both jars
   can remain. A failed download can never authorize deletion, even with
   continue_on_error enabled. Before retiring the old file the executor
   verifies the published file again.
6. Each required dependency absent from the installed source project set
   generates MissingDependency. The project ID is preferred with a version
   ID or unknown as a fallback. Optional dependencies are ignored. No
   dependency resolution or installation is performed.
7. For NewInstance, register a dedicated, existing, disjoint directory with
   RealEngine::with_new_instance_parent. Use the same registration on restart
   to list and undo these snapshots. A safe, unused single-component name
   becomes a new game folder, or name/.minecraft for Prism. Creation happens
   during Execute after backup. This provisions the game data tree only.
   Launcher registration, Minecraft installation and loader installation
   remain outside Stage 2. No parent is inferred from home directories.
8. The plan carries project and version IDs, the URL, primary filename in
   destination, expected SHA-512 in sha and advertised file size in size_bytes.
   The source is rechecked after lookup. Execution validates the fingerprint
   without another metadata query. A new plan is required after changes.

## Download and recovery limits

- Production GET uses rustls and HTTPS on exactly cdn.modrinth.com. Credentials,
  nonstandard ports and fragments are refused. All redirects are rejected,
  including same-host redirects. URLs never supply filesystem paths.
- Files must be single portable names with a .jar suffix, at most 240 UTF-8
  bytes, without separators, double dots, device names or drive tricks.
  Output is confined to mods. Size is limited to 256 MiB by headers and
  streaming byte counts. An absent primary size contributes zero to the
  initial progress estimate and reserves the full cap in preflight.
- GET and POST share a rate gate. HTTP 429 permits four attempts in total,
  with Retry-After, reset time or exponential backoff. Other failures abort
  that request. HTTP requests and body consumption use 30-second limits.
  The engine bounds the overall network task to 90 seconds including waits.
- A bounded channel feeds the blocking filesystem worker. It writes a unique
  temporary file beside the destination, checks the advertised size when
  known and the plan SHA-512, syncs and rereads the file for SHA-256, checks
  the prior destination and publishes atomically. Failed staging cleans up.
  No downloaded jar is executed by Carryover.
- The [Stage 1 manifest](STAGE-1.md#snapshot-layout) adds download records and
  optional new_root for new instances. Pending intent contains the computed
  after SHA-256 before publication. Undo checks the recorded hash, restores
  backed-up old files and leaves user-modified downloads as UndoConflict.
- Explicit cancellation finishes the current action. Cancelling during a
  download can leave both jar names until undo because retirement is a
  later action. Receiver closure interrupts staging and rolls back incomplete
  work. Keep Minecraft closed until reviewing the report. KeepBoth can also
  leave duplicate mod IDs. Hashes verify transport integrity against the
  supplied plan. They do not authenticate arbitrary hand-built plans or
  establish that a mod is safe to run. Protect the trusted snapshot store.
- The Stage 1 limitations around power loss, interrupted undo, incomplete
  game-lock coverage and concurrent external writers still apply.

## Verification

All writes and undo checks used temporary test fixtures. The archive fixtures
were generated in Rust and HTTP responses were faked. No live Modrinth call,
real instance, real snapshot store or manual game run was used. Linux only.
Native Windows and macOS execution remains for CI.

Targeted checks included the following commands.

```sh
cargo test -p carryover-types
cargo check -p ui --all-targets
cargo test -p engine -p backup
cargo test -p providers
cargo test -p engine --test stage2
cargo fmt && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace
```

See [operation lifecycle tests](crates/engine/tests/stage1.rs),
[mod integration tests](crates/engine/tests/stage2.rs) and
[provider tests](crates/providers/tests/modrinth.rs).

Final Linux workspace results were 82 passed, zero failures and one ignored
UI screenshot test requiring Wayland and Spectacle. Formatting and strict
workspace Clippy passed.
