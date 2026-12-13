# Parallel development

- The backend agent owns scanner, providers, resolver, migrators, backup, engine and launchers. The UI agent owns only ui. Coordinate changes to cli and workspace files with the maintainer.
- Never edit another agent’s crate. If you need a contract change, stop and write a short note with the proposed change and why it is needed.
- `crates/types` is locked. Only change it on explicit instruction, in its own small commit. Note the change in the PR description.
- Keep commits small and focused on one concern. Do not reformat unrelated files. Document the reason for every added dependency.
- Planning is read-only. Back up before execution, copy only, preserve originals and verify before reporting success. Never use lossy path conversion.
- Before finishing any task run the following from the workspace root. The second `--` forwards the lint flag to Clippy.

```sh
cargo fmt && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace
```

## Contract v0.5.0

- Use `cargo run -p carryover-cli -- instances` for the CLI smoke test. The binary is still `carryover`.
- Preserve the plan fingerprint, request, warnings, action order and IDs through review. Only toggle selection on non-Skip actions. Reject stale plans before backup.
- Apply mod changes through Plan and Execute. CopyAs preserves the original. Delete can only target a backed-up destination. Never delete migration sources. In-place updates can retire only the paired, backed-up destination jar after the download verifies.
- Check for receiver closure at action boundaries. Respect continue_on_error and inspect Report.failed even after Completed.
- Keep settings and API keys out of logs, fixtures with real credentials and version control.

- Preserve `Loader::Unknown` when detection is inconclusive. Require a supported loader before sending mod hashes to a provider.
- Keep the installed `ModInfo.file_name` separate from the primary target file in `UpdateStatus::Available`. Identify a selected mod by both local file name and project ID. An omitted selection means all eligible mods, an empty list means none.
- Keep scanner failures local. Emit `Unreadable { reason }` with the actual filename and no provider IDs. Use synthetic archive fixtures in tests. Never commit real mod files or scan the user's home in automated tests.
- Keep the download URL, version ID, filename and SHA-512 together from the same target build and primary file. Never substitute a secondary file.

- Run Execute and Undo checks only in temporary fixtures, including a separate temporary snapshot store. Never test writes against a live instance or the user's app data.
- Keep action paths relative to registered disjoint roots except for the restricted in-place mod mode. Skip nested links with SymlinkSkipped and keep session locks local. Preserve reviewed fingerprints and report actual CopyAs paths in resolved_destinations.
- Treat can_undo as a hint. Recheck hashes before restoration and preserve external edits. Never auto-delete snapshots. Keep the [Stage 1 safety matrix](STAGE-1.md) current.
- Emit Started first on Execute and Undo. Keep the original receiver open for Cancel, Report and the terminal event. Preserve cumulative bytes_done and structured failure kinds.
- Delete only a validated snapshot directory. Require explicit confirmation for force. Preserve pending recovery data by default.
- Real plans combine Stage 3 categories in one snapshot. Only [Mods] permits in-place updates. KeepBoth never duplicates mod jars. Keep CDN checks, byte limits, verification and backup order intact. Use fake HTTP and temporary game and snapshot roots for tests. See [Stage 3](STAGE-3.md).
