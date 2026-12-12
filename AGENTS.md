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
