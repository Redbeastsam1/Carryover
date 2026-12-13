# Stage 2 UI handoff — pairing confirmation needed

[Planner rules 4–5](../../STAGE-2.md#planner-rules) explain when the old jar is retired. They do not specify how a UI must associate a Delete with its Download when several mods change filenames.

Please confirm and document this invariant for in-place Mods-only plans under Overwrite.

- A Download whose source and destination differ is immediately followed in the original action order by exactly one Mods Delete. Its destination equals the Download's source path.
- A same-path Download stands alone. There is no Delete for migrations to another instance.
- The UI can group by adjacency and exact path equality, keep IDs opaque, and toggle both selection flags together. It should block execution on a missing, unrelated or orphaned Delete.

This matches the current [planner](../engine/src/real/planner.rs#L171) and [preflight checks](../backup/src/prepare.rs#L297). A documented guarantee would let the UI avoid guessing which installed jar a user has authorized it to retire.

Implementation paused during the initial contract review. No real file operations were enabled.
