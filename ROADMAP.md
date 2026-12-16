# Carryover roadmap

Rules for every agent: read AGENTS.md, this file, README.md and the handoff
files first. Work one phase at a time and stop with a handoff. Frozen tests stay
frozen. Nothing real ever runs against a real instance (temp dirs, or a COPY
under /tmp). Allowlisted HTTPS hosts only. Never modify existing launcher files.

## Done
- Scanner, Modrinth update checks, launchers discovery
- Backup, executor, undo, snapshots (stage 1) and mod updates (stage 2)
- Real planning for worlds, servers, options, configs, packs, screenshots,
  mods (stage 3); types v0.7
- UI: all screens, real mod updates, safety gates, demo data removed
  (phases 0, 1, 2a, 2b)

## In progress when this was written
- UI phase 2c (write-path audit, friendly errors, dialog safety)
- Backend stage 2.5 (realistic fixtures, canary, retries, throttling, perf)
- Backend phase 2 (Xaero, Litematica, schematics) if not yet merged

## Next
1. UI phase 3: show Xaero, Litematica, Schematics in Migrate (needs backend
   phase 2), server-address remap table for Xaero.
2. Backend phase 3a: release channels, analysis (duplicates, client-only,
   missing dependencies), config diff, diagnostics and rotating logs.
   Contract note (types v0.8) first, approved by the maintainer.
3. Backend phase 3b: Prism instance creation, .mrpack export and import.
4. Backend phase 3c: resource pack and shader pack updates.
5. UI phase 4: surface 3a-3c (channel filter, analysis badges, config diff
   screen, presets, instance creation form, mrpack buttons, disk usage).
6. UI phase 5: onboarding, About screen, accessibility, persistence checks.
7. Release work: CI green on Windows, macOS and Linux, packaging and release
   workflow, license and repository cleanup (replace the example.invalid URL),
   first-release checklist.
Later: CurseForge, dependency installation, more launchers, scheduled backups.

## Checkpoints (maintainer)
- CI green on all three systems before each phase.
- Real-copy test passed before the next real-write feature is enabled.
