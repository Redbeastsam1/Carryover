# Carryover backend handoff

> Historical handoff. See [Stage 2](STAGE-2.md) for v0.5 events, real mod planning and downloads.

> Historical v0.3 note. The [Stage 1 handoff](STAGE-1.md) covers the approved v0.4.0 changes and filesystem implementation.

**Branch** `feat/backend` · **Implementation through** `9b249bd` · **Shared contract** `carryover-types 0.3.0`

Carryover can now read installed Minecraft mods from a registered game directory and ask Modrinth which builds match a target Minecraft release and loader. The backend returns update statuses without installing anything. Use **`carryover real-mods`** for a live check of one game directory. The other CLI commands and Slint window still use mock data.

All 29 workspace tests passed locally on Linux. Automated tests use generated fixtures and fake HTTP. The live checks below ran separately. Windows and macOS layouts were simulated under temporary roots on Linux.

## Prism 26.4 Fabric investigation

Launcher discovery found the Flatpak instance under `instances/26.4 Fabric/minecraft/mods`. Only `entity_texture_features-7.2.9-26.4-fabric.jar` was copied to a private temporary directory for diagnosis. The original instance remained read-only. No mod files are included in Git and no instance hashes were sent to a provider.

The retained error on the copy was:

```text
fabric.mod.json: control character (\u0000-\u001F) found while parsing a string at line 7 column 0
```

The quoted description started on line 6 and contained literal newlines. The ZIP and identity fields were readable. The [Fabric parser](crates/scanner/src/metadata.rs) now tries strict JSON first. If parsing fails it escapes raw CR and LF inside quoted strings in memory, respecting escaped quotes and backslashes. If that retry fails it returns the original error. No descriptor is rewritten. The [synthetic fixture](crates/scanner/tests/fixtures.rs) covers LF, CRLF, escapes and an unrelated syntax error.

**Rescan result** — 23 top-level jars, 23 distinct SHA-512 hashes, 23 distinct mod IDs and zero read failures. All jars had a Fabric descriptor. The 25 metadata rows include two additional NeoForge descriptors. No mod ID occurred in separate jars.

| Observation | Interpretation |
|---|---|
| Entity Texture Features | Now reads as `entity_texture_features`, version `7.2.9`, with Minecraft range `*`. |
| LambDynamicLights 4.14.0+26.4 and Zoomify 2.17.2+mc26.4 | Both have Fabric and NeoForge descriptors with matching identities and versions. RealEngine prefers the Fabric entry for this instance. |
| `Essential_1-5-3_fabric_26-4.jar` | The top-level descriptor reports `essential-container` 1.0.0. The filename suggests 1.5.3. No nested payload version was inferred. |
| Essential container and Fabric Language Kotlin | Neither top-level descriptor supplied a Minecraft range to the scanner. |
| InvMove and Fabric API | InvMove’s filename mentions 26.3 and declares `>=26.3`. Fabric API’s build label includes 26.4.1 and declares `~26.4-`. These are metadata observations only. Compatibility was not tested in-game. |

## Exact v0.3 contract changes

[Types commit](crates/types/src/lib.rs) `106f2ad` contains the contract changes, round-trip tests and package version bump. The UI compiled unchanged. No new dependencies were required.

| Type | Change |
|---|---|
| `Loader` | Added `Unknown`. |
| `ModInfo` | Added `file_name: String`, `project_id: Option<String>` and `installed_version_id: Option<String>`. The file name is the local archive. IDs come from the installed hash match and remain absent for offline scans or unmatched files. |
| `UpdateStatus::Available` | Fields are `version: String`, `version_id: String`, `file_name: String`, `url: String`, `sha512: String`. The last three are from the target version's primary file. Secondary files are never substituted. |
| `UpdateStatus::Unreadable` | Added `reason: String`. The row uses the actual file name as its fallback ID and name, an empty installed version and no provider IDs. |
| `UpdateStatus::NoBuildForTarget` | `alternatives: Vec<Alternative>` replaces the string list. Real lookup leaves it empty. |
| `Alternative` | New struct with `project_id: String`, `title: String` and `url: Option<String>`. |
| `PlanRequest` | Added `mod_selection: Option<Vec<ModSelection>>`. Missing or null means all eligible updates. An empty list means none. Ignored if Mods is excluded. |
| `ModSelection` | New struct with `file_name: String` and `project_id: String`. Both must match the installed row. |

Selection is part of the immutable request and affects its fingerprint. Replan when changing the selection. Only action checkboxes can change after review. The mock uses the target primary filename for the destination and its SHA-512 for the Download action. RealEngine remains read-only.

## Discovery and live CLI

```sh
cargo run -p carryover-cli -- real-mods --path "/path/to/game" --loader fabric --mc 1.20.1
cargo run -p carryover-cli -- real-mods --path "/path/to/game" --loader fabric --mc 1.20.1 --target 1.21.1
```

Pass the game root containing `mods/`. Valid loaders are fabric, quilt, forge and neoforge. The target defaults to the installed Minecraft version. The CLI registers only the chosen root, sends a notice to stderr and prints tab-separated file, mod name, installed version and status columns to stdout. The CLI reads each local file name from the ModInfo event produced by Engine::submit. There is no second scan or filename guessing.

For automatic registration use `RealEngine::new(launchers::discover())?`. [Discovery](crates/launchers/src/lib.rs) returns a deduplicated vector of instances. It runs synchronously, so use a worker for UI integration. IDs are SHA-256 digests of native canonical game paths with a game- prefix. Moving a root can change its ID. Changing a display name does not.

| Platform | Prism data directory | Vanilla game root |
|---|---|---|
| Linux | `~/.local/share/PrismLauncher` and `~/.var/app/org.prismlauncher.PrismLauncher/data/PrismLauncher` | `~/.minecraft` |
| Windows | `%APPDATA%\PrismLauncher` | `%APPDATA%\.minecraft` |
| macOS | `~/Library/Application Support/PrismLauncher` | `~/Library/Application Support/minecraft` |

- Prism reads InstanceDir from prismlauncher.cfg relative to the data directory or as an absolute path. It defaults to instances. The display name comes from instance.cfg and the Minecraft release and loader from mmc-pack.json. The root is .minecraft, falling back to minecraft.
- [Vanilla detection](crates/launchers/src/vanilla.rs) uses the selected or most recently used profile and installed version metadata. It checks inherited releases, loader libraries and recognizable version IDs. A lone installed version can provide a fallback. Results are best-effort.
- A chosen folder qualifies with a mods or saves directory or an options.txt file. Use folder_with to supply known metadata.
- Unresolved loaders use `Loader::Unknown`. An unresolved Minecraft release is reported as `unknown`. Supply a supported loader for update checks.

### Live comparison with fake HTTP

- Both CLI invocations above were exercised against a generated Fabric fixture and a corrupt jar. Under v0.3 the valid entry is Unknown and the corrupt entry is Unreadable with the ZIP error. The valid fixture had no Modrinth match and the corrupt jar was excluded from HTTP. Before and after snapshots matched for paths, file digests and modification times.
- Separate requests to the two live batch endpoints used a published Sodium SHA-512 from the [public project version list](https://api.modrinth.com/v2/project/sodium/version) and an invented digest. Lookup identified mc1.20-0.4.10. The Fabric 1.21.1 update returned mc1.21.1-0.8.15-fabric. The invented hash was omitted and an unsupported target returned an empty map. These results matched the fake status logic.
- The v0.3 Rust client also checked a published Sodium digest, independently of the Prism scan. It returned installed project `AANobbMI`, installed version ID `vgceLbdH`, target version ID `P6SEPTir`, primary filename `sodium-fabric-0.8.15+mc1.21.1.jar`, a CDN URL and a 128-character SHA-512. The URL encoded the plus sign as `%2B`. No file was downloaded.
- Live replies contained additional version fields and successful responses reported 300 remaining requests and a zero-second reset. Fakes use minimal version objects and typically omit quota headers unless exercising backoff. No incompatible response shape was observed. No live 429 was triggered. Retry timing remains covered by fake HTTP only.
- The User-Agent uses the project name, Cargo package version and repository metadata. There was no configured remote or repository URL, so the [provider manifest](crates/providers/Cargo.toml) uses `https://example.invalid/carryover` until a public repository is available.

## 1. Changes by commit

| Commit | Change | Main files |
|---|---|---|
| `473ea5f` | Read-only scanner, typed metadata, hashes and per-file errors | [Archive reader](crates/scanner/src/lib.rs), [metadata parsers](crates/scanner/src/metadata.rs), [fixtures](crates/scanner/tests/fixtures.rs) |
| `3c2ebfb` | Modrinth batch requests, rate handling and injectable HTTP | [Provider interface](crates/providers/src/lib.rs), [client](crates/providers/src/modrinth.rs), [offline tests](crates/providers/tests/modrinth.rs) |
| `5698ab2` | Real instance registration, asynchronous queries and end-to-end test | [Engine export](crates/engine/src/lib.rs), [real backend](crates/engine/src/real.rs), [integration test](crates/engine/tests/real.rs) |
| `7ed9009` | Cargo repository placeholder and versioned User-Agent | [Provider](crates/providers/src/modrinth.rs) |
| `617782a` | Discovery and OS layout fixtures | [Launchers](crates/launchers/src/lib.rs), [tests](crates/launchers/src/tests.rs) |
| `bb63432` | Same-scan paths associated with mod results | [Real engine](crates/engine/src/real.rs) |
| `3db26ea` | Read-only live mod table | [CLI](crates/cli/src/real_mods.rs) |

The affected crate manifests and [Cargo.lock](Cargo.lock) record the dependency changes. The v0.3 follow-up updated types, providers, launchers, engine fixtures and CLI. The UI, resolver, migrators and backup crates were left unchanged. The original [foundation handoff](CARRYOVER-FOUNDATION.md) describes the earlier mock-only milestone.

## 2. How a check runs

1. The caller registers a list of `Instance` values. Each root is the game directory containing `mods/`. For Prism, supply the instance’s game directory, not the top-level launcher directory.
2. The caller submits `CheckModUpdates { instance, target_version }`. The instance string identifies a registered entry. It is never interpreted as a path.
3. The engine resolves the ID and calls the scanner on a Tokio blocking worker. Archive reads, hashing and parsing stay off the async event loop.
4. Each valid mod becomes a `ModInfo` row paired with its jar’s SHA-512 hash. If a jar has descriptors for several loaders, the engine prefers entries matching the registered loader when available.
5. The provider deduplicates hashes for lookup, identifies installed Modrinth versions, and requests compatible builds using the registered loader and requested release.
6. Results are matched by hash and mapped back to the original rows. Unreadable files are appended with their scanner errors.
7. The caller receives `Event::Mods` followed by `Event::Completed`. A command-level failure instead ends the stream with `Event::Error`.

### Supported commands

| Command | Behavior | Network |
|---|---|---|
| `Instances` | Returns the supplied instance list | None |
| `Mods { instance }` | Reads local metadata with update status initially unknown | None |
| `CheckModUpdates { instance, target_version }` | Scans locally and checks compatible Modrinth builds | HTTPS when there are hashes to check |
| Other commands | Returns an explicit read-only backend error | None |

The public [Engine trait](crates/engine/src/lib.rs) remains unchanged. Each submission has its own Tokio receiver. Dropping it stops the asynchronous query, although a blocking filesystem scan that has already started can finish in the background.

### Example integration

Use a Tokio runtime with I/O and timers enabled. This example assumes the caller already has a registered instance and a target version. Calling it with the production client can contact Modrinth.

```rust
use carryover_types::{EngineCommand, EngineError, Event, Instance, McVersion, ModInfo};
use engine::{Engine, RealEngine};

async fn check_updates(
    instance: Instance,
    target_version: McVersion,
) -> Result<Vec<ModInfo>, EngineError> {
    let id = instance.id.clone();
    let engine = RealEngine::new(vec![instance])?;
    let mut stream = engine.submit(EngineCommand::CheckModUpdates {
        instance: id,
        target_version,
    });

    let mut result = None;
    while let Some(event) = stream.recv().await {
        match event {
            Event::Mods(rows) => result = Some(rows),
            Event::Completed => break,
            Event::Error(error) => return Err(error),
            _ => {}
        }
    }
    result.ok_or_else(|| EngineError::Failed("Missing mod list".into()))
}
```

For repeated checks, keep one engine alive so requests share the HTTP client and rate-limit state. Use `RealEngine::with_http` to supply a fake transport in tests.

## 3. Scanner details

[scan_mods](crates/scanner/src/lib.rs) accepts a mods folder and returns `io::Result<Vec<ScanEntry>>`. Use `read_jar` for a single archive.

| Type | Contents |
|---|---|
| `ScanEntry` | Native `PathBuf` and an independent `io::Result<Jar>` |
| `Jar` | Lowercase hexadecimal SHA-1 and SHA-512 of the original file, plus a list of mods |
| `ModMeta` | ID, name, version, loader, declared dependencies, Minecraft version constraints and optional environment |
| `Dependency` | ID, loader-specific relationship, version expressions and optional side |
| `Environment` | Client, server or both. Missing declarations remain unset |

### Metadata coverage

| Archive member | Interpretation |
|---|---|
| `fabric.mod.json` | Fabric ID, name, version, environment and dependency maps including depends, recommends, suggests, conflicts, breaks and requires |
| `quilt.mod.json` | Quilt loader metadata, names, string and object dependencies, optional entries, breaks and Minecraft environment |
| `META-INF/mods.toml` | Forge mod list and dependencies scoped to each mod ID |
| `META-INF/neoforge.mods.toml` | NeoForge mod list, dependency types, version ranges and sides |
| `mcmod.info` | Legacy Forge arrays, modList wrappers or individual objects, mcversion and dependency strings |

For Forge-style version placeholders, the scanner looks for `Implementation-Version` in `META-INF/MANIFEST.MF`. A missing display name falls back to the ID. A missing version becomes `unknown`. Dependency ranges are collected as declarations. The scanner does not solve dependency constraints.

### Filesystem and error behavior

- Scans direct children only, accepts case-insensitive `.jar` extensions and sorts results by path. Files such as `.jar.disabled` are ignored.
- Opens archives for reading and never extracts ZIP members. SHA-1 and SHA-512 are streamed together using a 32 KiB buffer.
- Rejects a symlink at the supplied mods directory or jar entry and rejects non-regular jar entries. Each metadata member has a 1 MiB decompressed read limit.
- An inaccessible folder fails the query. An invalid archive, unreadable file, oversized descriptor or unsupported descriptor set produces a per-file error while other jars continue.
- The scanner retains the underlying error. The engine exposes the diagnostic through `Unreadable { reason }`. The provider receives no hash for that file.
- This is metadata inspection, not a full integrity check of every ZIP member. Missing or malformed descriptors can prevent otherwise readable archives from being identified.

## 4. Modrinth client

[ModrinthClient](crates/providers/src/modrinth.rs) implements the existing `Provider` and `Modrinth` traits. A separate `Http` trait lets production use `RustlsHttp` while tests supply responses in memory.

The shared `ModInfo` type does not carry hashes. The engine binds one SHA-512 per installed row using `with_hashes`. The provider checks that row and hash counts agree. Multi-mod jars can share a digest without triggering duplicate lookups.

| Operation | Method and endpoint | Request fields |
|---|---|---|
| [Identify installed versions](https://docs.modrinth.com/api/operations/versionsfromhashes/) | `POST /v2/version_files` | hashes, algorithm |
| [Look up compatible builds](https://docs.modrinth.com/api/operations/getlatestversionsfromhashes/) | `POST /v2/version_files/update` | hashes, algorithm, loaders, game_versions |

The production host is `https://api.modrinth.com`. The client uses SHA-512, sorts and deduplicates hashes, and sends at most 100 distinct hashes per batch. It supports Fabric, Quilt, Forge and NeoForge. Vanilla has no supported mod-loader filter. Request bodies exclude local paths, jar contents, instance names and API keys.

### Update status mapping

| Installed lookup | Compatible lookup | Returned status |
|---|---|---|
| Hash absent | Any | `Unknown` |
| Known | No matching build | `NoBuildForTarget` with an empty alternatives list |
| Known | Different project ID | `Unknown` |
| Known | Same project and version IDs | `Current` |
| Known | Same project, different version ID and usable primary file | `Available` with target download metadata |
| Known | Different version but no usable primary file | `Unknown` |

The comparison uses Modrinth version IDs. A compatible build for another Minecraft release can have a lower version number. The client does not rank versions semantically or discover alternative projects.

### HTTP behavior

- Rustls HTTPS, redirects disabled, 30-second timeout per request and a versioned Carryover User-Agent.
- One shared request gate coordinates rate-limit timing across checks on the same client. See [Modrinth’s API overview](https://docs.modrinth.com/api/).
- HTTP 429 triggers up to three retries after the first attempt. The client uses the longer numeric delay from Retry-After and X-RateLimit-Reset when supplied. Otherwise it waits 1, 2 and 4 seconds between attempts.
- A successful response with zero remaining quota delays the next request until reset, with a 60-second fallback.
- Transport failures, invalid JSON, invalid response shapes, other unsuccessful HTTP statuses and exhausted retries become engine errors. A provider failure ends the check without a partial status list.

## 5. Dependencies

| Crate | Additions and purpose |
|---|---|
| [scanner](crates/scanner/Cargo.toml) | zip with DEFLATE support for jars, serde_json and toml for metadata, sha1 and sha2 for digests. tempfile isolates test fixtures. |
| [providers](crates/providers/Cargo.toml) | reqwest with rustls and JSON support for HTTPS, serde and serde_json for version responses and request bodies, Tokio for timing and coordination. Test-only test-util enables paused time. |
| [engine](crates/engine/Cargo.toml) | Local scanner and providers crates. Test-only zip, tempfile and serde_json build archives and verify fake HTTP requests. |

## 6. Verification and reproduction

Run from the backend worktree with the Rust toolchain and native prerequisites described in the [README](README.md). On the original Fedora development machine, verification used `source ~/.cargo/env` and `source /tmp/carry-tools/env` for the temporary compiler setup.

```sh
cargo fmt && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace
```

All three commands passed. The previous 24 tests passed alongside five new tests covering multiline descriptors, v0.3 serialization, primary file selection, paired mod selection and unknown Prism loaders. The launcher tests exercise OS layouts, custom instance directories, profile and version fallback, folder markers and malformed metadata. They never query the real home directory.

| New test | What it verifies |
|---|---|
| `mixed_scan_is_read_only` | Unicode path, uppercase extension, both digests, ignored files, corrupt ZIP, malformed JSON, oversized metadata and unchanged valid file |
| `quilt_and_legacy` | Quilt environment, version declarations and legacy Forge dependency parsing |
| `forge_variants_keep_dependencies_scoped` | Multiple mods in each TOML format, manifest substitution and dependency-side handling |
| `does_not_follow_links` | Rejects a symlinked jar on Unix |
| `matches_by_hash_and_version_id` | Request shape, User-Agent, deduplication, response ordering and update statuses |
| `batching_and_limits` | Empty inputs, 101 hashes split into two batches, retry timing and exhausted quota |
| `bounded_retry_and_errors` | Retry ceiling, exponential delays, HTTP failure and malformed version data |
| `real_archive_to_mock_http` | A valid and corrupt jar together, unregistered ID rejection, offline listing, target forwarding, update result and unchanged files |

To rerun the backend suites without contacting Modrinth, use the following commands. Cargo may still need to fetch build dependencies on a fresh machine.

```sh
cargo test -p launchers
cargo test -p scanner --test fixtures
cargo test -p providers --test modrinth
cargo test -p engine --test real
```

## 7. Remaining work

1. Validate representative multi-mod installations on native Windows, macOS and Linux. Add regression fixtures for any metadata variations found.
2. Decide how the UI switches between mock and real queries. Replace the repository placeholder once a public URL is available.
3. Adopt the v0.3 filenames, per-file diagnostics and structured update selections in the UI.
4. Implement dependency resolution, alternative project discovery and other providers separately.
5. Route installation through the existing review, fingerprint validation, backup, execution and verification workflow. The current real backend cannot download, overwrite, delete or migrate files.
