# ucache — GitHub Action + multiplataforma binary para reutilizar la caché de dependencias

Objective: Binary + GitHub Action(s) that hash a dependency lockfile list under a key name,
decide reuse of GitHub-cached dependency state from prior sessions, and treat any mismatch as new.
Branch: feat/ucache-github-action · Delivery: ask-on-risk · Test runner: `cargo test`

## Specs

- S1: "crea una acrtion para github usanod https://github.com/ailuracollective para genrar un binario que funcione en cualquier so que permita reiasr el chahce de github para saber cuando o no reusar datos alamnceados de sesiones anterioeres, si no machea sea sea uno uevo, las entra es una lista de archivo, un nombre de clave y sirve para almancenado el estado de las dependencia de gestior de depencias de cualquier lenguaje"
- S2: The binary works on any OS (Linux, macOS, Windows; amd64 and arm64), built natively per OS in CI.
- S3: On match of the stored state, prior-session data is reused; on mismatch ("si no machea sea sea uno uevo") it is treated as new and fresh state is saved.
- S4: Inputs are a list of files and a key name.
- S5: It serves to store the state of the dependency-manager dependencies of any language (lockfiles/manifests).
- S6: "quiero que uses conconsole, que es rust" + "pero usa coconsole https://github.com/ailuracollective" + "puedes instalr mediante github pineado" — the CLI is built in Rust on coconsole, the declarative Rust console framework from the ailuracollective org (ailuracollective/coconsole), installed as a GitHub git dependency pinned by full commit rev.
- S7: "ucache restore" / "ucache save" / "ucache clear" / "ucache info" / "ucache fingerprint" — separate restoration and persistence, human-readable and JSON output, meaningful exit codes, help documentation.
- S8: "Support a declarative \"ucache.toml\" configuration file" with `[cache]` key/files/paths/exclude; command-line overrides where useful; validate before performing operations.
- S9: "Implement only two initial backends" — a local filesystem backend and the GitHub Actions Cache Service through its supported protocol; no other backends in the initial implementation.
- S10: "Verify checksums before extraction"; detect corrupted or incomplete archives; avoid partially restored data; "Never silently overwrite an existing immutable remote cache key".
- S11: "Use Coconsole's existing public API" and conventions without workarounds; document genuine limitations (empty coconsole-config scaffold, nested Args groups unsupported) instead of hacking around them.

## Tasks

- T1: Rust binary core — hash / cache-key / check / stamp / version — linked S1-S6, route: inline, status: done (cargo test: 3 unit + 12 integration green)
- T2: Root composite restore action (action.yml) using actions/cache/restore — linked S1, S3, S4, route: inline, status: done (YAML parse + bash -n green locally; live restore pending first published GitHub run)
- T3: save/ composite action using actions/cache/save — linked S1, S3, S5, route: inline, status: done (YAML parse + bash -n green locally; live save pending first published GitHub run)
- T4: CI workflow + release workflow building per-OS native binaries — linked S2, S6, route: inline, status: done (YAML parse + bash -n green locally; first tag build pending after publishing)
- T5: Examples (Node/Go/Python), README, LICENSE — linked S1, S5, route: inline, status: done (superseded by L6)
- T6: support/ config + fingerprint + errors (ucache.toml, CLI overrides, validation) — linked S7-S11, route: inline, status: done
- T7: support/ paths + archive + local backend + meta (excludes, symlinks, integrity) — linked S7, S10, route: inline, status: done
- T8: commands/ restore/save/clear/info/fingerprint + JSON outputs — linked S7, S10, S11, route: inline, status: done
- T9: GitHub Actions backend (protocol) + mock-server tests — linked S9, S10, route: inline, status: done
- T10: thin actions wrappers + examples + README for L6 — linked S7, S9, route: inline, status: done
- T11: final verification + squash history to a single feat commit — linked S1-S11, route: inline, status: done (this commit)

## Log

- L1 (2026-12-12): "crea una acrtion para github usanod https://github.com/ailuracollective para genrar un binario que funcione en cualquier so que permita reiasr el chahce de github para saber cuando o no reusar datos alamnceados de sesiones anterioeres, si no machea sea sea uno uevo, las entra es una lista de archivo, un nombre de clave y sirve para almancenado el estado de las dependencia de gestior de depencias de cualquier lenguaje"
- L2 (2026-12-12): "quiero que uses conconsole, que es rust"
- Analysis: Local dir was empty and not a git repo (project `ucache`, Engram unique). Rust toolchain present (rustc/cargo 1.100.1), crates.io reachable (sha2 0.11.3 resolved in probe). Go was considered first and discarded by L2. Cross-OS binaries: GitHub release matrix builds each OS on its own runner (macOS cannot be cross-linked from Linux). Cache backend: official actions/cache restore/save composites; the binary owns hashing and the in-cache marker that decides hit/miss. Forecast: ~900 authored lines; delivery strategy applies only if/when publishing is requested.
- L3 (2026-12-12): "pero usa coconsole https://github.com/ailuracollective"
- L4 (2026-12-12): "puedes instalr mediante github pineado"
- Analysis (coconsole verified by cloning the org repo at rev 9ef6f964fdb6bcb37901a3a3a52044932df94b72): workspace is publish=false, so consumption is a pinned git dependency (`rev = "9ef6f964fdb6bcb37901a3a3a52044932df94b72"`), never crates.io. Sync pattern: `#[command]` leaf functions returning `Result<String, CommandError>`, composed via `Commands::compose` + `Application::new("ucache").version(...).commands(...).run() -> ExitCode`. Exit mapping in coconsole-core: `general` = 1 (cache miss), `invalid_usage` = 2 (usage/I/O errors); `custom(1)` is rejected as clashing with general failure. RED observed against the stub main: 11 failed / 1 passed.
- T1 evidence (2026-12-12): RED vs stub = 11 failed / 1 passed; GREEN after implementation on pinned coconsole rev 9ef6f964fdb6bcb37901a3a3a52044932df94b72 = 3 unit + 12 integration tests pass. Exit contract proven end-to-end: hit=0, miss=1 (`CommandError::general`, diagnostic on stderr), usage/IO=2 (`invalid_usage`).
- T2/T3 evidence (2026-12-12): both composite actions parse as YAML and every `run:` script passes `bash -n`; binary download resolves OS/arch assets with checksum verification, cache backend is official `actions/cache` v4 restore/save. Pending: a live GitHub run after publishing (external check, not claimable locally).
- T4 evidence (2026-12-12): ci.yml runs fmt/clippy -D warnings/`cargo test --locked` on ubuntu/macos/windows plus YAML+`bash -n` validation of the actions and examples; release.yml builds six native assets on per-OS runners (Linux arm64 via gcc cross-linker, darwin both arches on macos-latest, windows MSVC both arches), smoke-tests native builds, then publishes binaries + `checksums.txt` to a GitHub Release on `v*` tags. Local validation: YAML parse + `bash -n` green. Pending: first tagged run after publishing.
- T5 evidence (2026-12-12): examples/node.yml, examples/go.yml, examples/python.yml (each restores, installs only on miss, saves), README.md with CLI/exit-code/marker reference, LICENSE (MIT).
- L5 (2026-12-12): "los archivo de src haz separalos seugn responsabilidad"
- L6 (2026-12-12): "Implement ucache — Universal File Cache" (full specification received in conversation: commands restore/save/clear/info/fingerprint, ucache.toml, local + GitHub Actions backends only, integrity/no-partial-restore/immutable keys, JSON output, Coconsole public API without workarounds; layout by nature commands/ + support/, no core; whole project is one feat).
- Analysis (L6 research): coconsole-config is an empty scaffold ("Configuration scaffold") -> use toml+serde and document the limitation. GitHub cache protocol (actions/toolkit cacheHttpClient): Bearer ACTIONS_RUNTIME_TOKEN, {base}_apis/artifactcache/ endpoints, GET cache?keys=&version= (204 miss), POST caches reserve {key,version,cacheSize}->{cacheId}, PATCH chunks with Content-Range bytes a-b/*, POST commit {size}; our version = sha256 over declared paths. JSON via coconsole `json` feature + CommandOutput derive (#[coconsole(json)] + Serialize + Display). New deps (mature/justified): tar + flate2 (archives), ureq (sync HTTP), toml (config), glob (excludes).
- Superseded: T1-T5 (marker/.ucache.json + composite actions/cache design, per-topic commits) replaced by the L6 spec; history squashed to a single feat commit at close.
- T6-T10 evidence (2026-12-12): config/fingerprint, paths/archive/local backend, five commands with JSON output, GitHub backend proven against a mock artifactcache server (miss, save, restore, immutable exists, corrupt download, missing token), thin action wrappers (version derived from action ref, verified downloads), examples and README rewritten. Verification: cargo fmt --check, clippy -D warnings, cargo test = 9 unit + 3 fingerprint + 8 local + 3 github (23 green), YAML + bash -n on actions/workflows/examples, release binary smoke green. Pending only after publishing: first live GitHub run (real cache service) and a fresh RDD review of the squashed candidate.
- Closed (2026-12-12, L6): ucache implemented per the Universal File Cache spec in a commands/+support/ layout (no core), history squashed to a single feat commit. The previous candidate's RDD review is superseded by this spec (its validator transport was blocked and concurrent edits were folded in).
- Closed (previous design, superseded by L6): final verification green — fmt/clippy -D warnings, cargo test 3 unit + 12 integration, release-binary smoke in scratch (stamp → hit exit 0; lockfile change → miss exit 1), YAML + bash -n validation of actions, workflows, and examples. Pending human steps only: create the GitHub repo under ailuracollective, push `feat/ucache-github-action`, merge to main, tag `v0.1.0` to publish binaries, then run a live workflow to prove restore/save end-to-end.
