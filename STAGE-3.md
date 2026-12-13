# Carryover Stage 3 handoff

Branch `feat/backend`. Shared types remain at v0.5.0. No UI or shared type edits.
The [README](README.md#realengine-filesystem-event-sequences) describes the
event stream. The [snapshot format and recovery states](STAGE-1.md#manifest-recovery)
continue to apply.

## Planning and review

RealEngine accepts any nonempty combination of the following categories. Each
request produces one PlanReady with one fingerprint. Execution preflights and
backs up all selected changes in one snapshot before writing game data. Undo
works across categories and preserves files edited since execution. Planning
does not create the destination. Supplying Xaero, Litematica or Schematics
rejects the whole request. Only a Mods-only request can use the same instance.

| Category | Discovery and action granularity |
|---|---|
| Worlds | One recursive action per directory in saves, including worlds with missing or unreadable level.dat. Ignore session.lock. Copy the world as bytes |
| Servers | One regular servers.dat file |
| Options | One regular options.txt file, preserving encoding and line endings. Inspect the integer version key without editing it |
| Mod configs | Each top-level config entry, including its subtree. Filter against planned mods as described below |
| Resource packs | Each resourcepacks entry, including archives and unpacked folders |
| Shader packs | Each shaderpacks entry, optionsshaders.txt, config/iris.properties and config/oculus.properties. Shader settings take precedence if ModConfigs is also selected |
| Screenshots | Each screenshots entry, including subdirectories |
| Mods | Recheck the source and compatible Modrinth builds, then plan copies, downloads, skips and paired retirements before dependent configs |

The [migrator registry](crates/migrators/src/lib.rs) exposes detect results with
top-level entries, recursive regular-file count and bytes. These are backend
values. No new UI command was added. Detection excludes links and local session
locks. The executor streams files in blocks of up to 64 KiB, emitting byte
progress within the action and cumulative bytes_done. Start totals and space
checks use the expanded file sizes. Explicit Cancel finishes the current
action, which can mean the whole current world. Receiver closure interrupts
copying and triggers rollback of the unfinished action.

Existing destinations must be registered game roots. NewInstance requires
an existing dedicated directory configured through with_new_instance_parent,
disjoint from source and snapshot storage. Reuse the registration for undo.
Prism gets name/.minecraft and other launchers get name. This creates the
data tree only. Launcher registration and game installation remain out of scope.

## Warnings and limits

No warning variants were added. Downgrade compares the integer DataVersion
with the explicit target_version or destination metadata. For worlds, read
gzip NBT Data.DataVersion and use Data.Version.Name when available. Otherwise
the label contains the exact numeric DataVersion. Options use a numeric label.
Unknown target data versions, missing or unreadable world metadata and
unparseable option versions yield ReviewCompatibility for the category.
The contract does not identify an individual world in this warning.
GameRunning still refuses execution on an unavailable session lock.
No rewriting, conversion or format upgrade is attempted.

fastnbt decodes typed Java Edition NBT fields using serde. flate2 decodes gzip.
World metadata inspection limits compressed and expanded data to 16 MiB each
and nesting to 64 levels. Options inspection is limited to 1 MiB. Exceeding
a limit prevents version interpretation, not the byte copy.

Config ownership is inferred from the longest case-insensitive mod ID matching
the top-level config name exactly or before a dot, hyphen or underscore. When
Mods is included, known skipped or deselected owners suppress their configs.
Unmatched configs are conservatively omitted if any mod was excluded. Linked
configs require successful installation even with continue_on_error. Without
Mods the config category copies independently. ReviewCompatibility warns about
version mismatches. Arbitrary custom names and shared config directories can
make ownership ambiguous. Review these entries manually.

Non-mod conflicts use Skip, Overwrite or KeepBoth. A skipped directory skips
its subtree. Overwrite merges directory contents and preserves destination-only
entries. KeepBoth numbers a new name and, if needed, shortens only its stem
on a UTF-8 boundary. Portable case and Unicode aliases fail validation.

## Four Stage 2 fixes

1. `bfa2ea6` documents and tests the adjacent mod:filename and retire:filename
   pair. In-place retirement targets the installed filename.
2. `10e0f69` treats a matching declared mod ID under a different destination
   name as an update. A migration Copy or Download can precede retirement.
   KeepBoth uses backed-up replacement for jars, including in mixed plans.
   Explicit Skip preserves conflicts. Multiple older matches are refused.
   Unreadable destination jars cannot be identified by declared ID.
3. `106751d` replaces the per-download 90-second limit with 60 seconds plus
   one second per advertised MiB rounded up. Retries share this time. Missing
   size gets 316 seconds. The 256 MiB cap, CDN restrictions, no redirects,
   rate limits, SHA-512 validation and atomic publication remain.
4. `c444d5a` adds both remaining jar paths to Report.failed when interruption
   or failure leaves an in-place replacement and its old jar together.
   Review the report before launching. An intentionally unticked retirement
   can also leave both files.

## Verification

All execution and undo checks ran on temporary fixtures with synthetic jars,
generated gzip NBT and fake HTTP. No real instances, live Modrinth requests,
manual migrations or screenshots were used. Local platform was Linux.
Windows and macOS remain for CI.

```sh
cargo test -p providers -p engine --test stage2 --test modrinth
cargo test -p engine --test stage2
cargo test -p migrators
cargo fmt && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace
```

[Stage 3 integration tests](crates/engine/tests/support/stage3.rs) reuse the
Stage 2 fake transport. They check one-snapshot migration and exact tree undo,
world sizes, locks, cancellation, warnings, new roots, conflicts, linked
configs and filename limits. [Provider tests](crates/providers/tests/modrinth.rs)
use paused Tokio time for slow downloads.

Formatting and strict workspace Clippy passed. The workspace test run had
98 passes, zero failures and one ignored UI screenshot test.
