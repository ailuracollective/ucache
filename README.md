# ucache

[![CI](https://github.com/ailuracollective/ucache/actions/workflows/ci.yml/badge.svg)](https://github.com/ailuracollective/ucache/actions/workflows/ci.yml)
[![Release](https://github.com/ailuracollective/ucache/actions/workflows/release.yml/badge.svg)](https://github.com/ailuracollective/ucache/actions/workflows/release.yml)

> [!WARNING]
> **Experimental — do not use in production.** `ucache` is a real-world
> validation exercise for [Coconsole](https://github.com/ailuracollective/coconsole):
> its APIs, behavior, and the GitHub Action may change without notice.
> We do not recommend using the action yet.

Universal file cache for **GitHub Actions**: fingerprint the files you
declare, restore and save cache paths through the GitHub Actions cache
service. Language agnostic by design — you declare which files determine
cache validity and which paths to cache; `ucache` never guesses languages
or package managers. (The local backend exists as the deterministic
test/self-hosted foundation underneath, not as a supported surface
outside GitHub Actions.)

```console
$ ucache fingerprint --key deps --file Cargo.lock
fingerprint: <sha256>
cache-key: deps-linux-x86_64-<sha256>
```

## Install

- **GitHub Actions** (the supported surface): use the actions below —
  they download a checksum-verified binary automatically. Nothing to install.
- **Direct binary** (self-hosted runner images, Linux/macOS):

  ```sh
  curl -fsSL https://raw.githubusercontent.com/ailuracollective/ucache/v0.1.0/scripts/install.sh | sh
  ```

  Installs to `~/.local/bin` (override with `UCACHE_INSTALL_DIR`),
  verifies SHA-256 against the release `checksums.txt`, and defaults
  to the `latest` release (pass a version argument to pin one).
  Windows: use the action. Building from source is for contributors
  and custom runner images, not a general local install path.
- **From source**: `cargo install --git https://github.com/ailuracollective/ucache --rev v0.1.0 --locked`

## Commands

| Command | Purpose |
| --- | --- |
| `ucache restore` | Fetch the entry for the current fingerprint and install it to the declared paths. A miss exits 0 with `status: miss`. |
| `ucache save` | Archive the declared paths and store them under the current fingerprint. Existing keys are immutable: re-saving reports `status: exists`. |
| `ucache clear` | Remove local entries (single key, or `--all`). Unsupported on the GitHub backend. |
| `ucache info` | Show metadata for the current entry (`--all` lists local entries). |
| `ucache fingerprint` | Print the cache key for the declared files without touching any backend. |
| `ucache asset-name [--target <triple>]` | Print the release asset name for a target triple (default: host). |
| `ucache stage-binary --out <dir> [--source <path>] [--source-dir <dir>] [--target <triple>]` | Copy a built binary into place under its bare or release-asset name. |
| `ucache checksums <dir>` | Print a `checksums.txt` manifest for a directory of assets. |

The last three are workflow utilities (release staging and checksums), not cache operations.

Common flags: `--key`, `--file` (repeatable), `--path` (repeatable),
`--exclude` (repeatable glob), `--config`, `--backend local|github`,
`--cache-dir`, `--allow-missing`. A global `--json` flag (from the
Coconsole framework) switches every command to machine-readable JSON.

Exit codes: `0` success (including restore miss and save already-exists) ·
`1` operational failure (corrupt/incompatible archive, backend error) ·
`2` usage error (invalid config/flags, missing reference files).

## Configuration

`ucache.toml` in the working directory is picked up automatically:

```toml
version = 1

[cache]
key = "project-dependencies"
files = [
    "Cargo.lock",
    "rust-toolchain.toml",
    ".cargo/config.toml",
]
paths = [
    "~/.cargo/registry",
    "~/.cargo/git",
    "target",
]
exclude = [
    "target/debug/incremental/**",
]
```

CLI flags override config values (exclusions from both are combined).
Unknown fields and unsupported versions fail validation with the file and
reason named. The backend defaults to GitHub Actions when
`ACTIONS_CACHE_URL`/`ACTIONS_RESULTS_URL` and `ACTIONS_RUNTIME_TOKEN` are
present, and to local storage otherwise; `--backend` forces a choice.

Several independent caches can live in one file as named `[[cache]]`
entries — the monorepo shape. Each entry has its own `key`, `files`,
`paths`, and `exclude`; select one per invocation with `--cache <name>`
(the actions accept `config` + `cache` inputs the same way):

```toml
[[cache]]
name = "web"
key = "web-deps"
files = ["package-lock.json"]
paths = ["node_modules"]

[[cache]]
name = "api"
key = "api-deps"
files = ["Cargo.lock"]
paths = ["target"]
```

Entries are independent: changing one component's lockfile invalidates
only its entry. A multi-entry file without a selector is an error that
lists the available names. A legacy single `[cache]` table keeps working
and stays selectable when it carries a `name`.

## In CI

The supported surface is the composite actions below: they compute the
fingerprint key with a checksum-verified binary and delegate the
transfer to the official `actions/cache` steps:

```yaml
- uses: ailuracollective/ucache@v0.1.0   # id: ucache
  with: { key: node-deps, files: "package-lock.json", path: node_modules }
- if: steps.ucache.outputs.cache-hit != 'true'
  run: npm ci
- if: steps.ucache.outputs.cache-hit != 'true'
  uses: ailuracollective/ucache/save@v0.1.0
  with: { key: node-deps, files: "package-lock.json", path: node_modules }
```

Running `ucache restore`/`save` directly from `run:` steps only makes
sense on self-hosted runners that control their own environment (see
`direct-cli.yml`); on hosted runners it cannot reach the cache service,
and ucache refuses the implicit local fallback there.

Runnable templates are in [`examples/`](examples/): Node, Go, Python, Rust
(dependencies + compiled binary), parallel build/test/e2e jobs
(`parallel-test-e2e.yml`), cached Rust toolchain and downloaded tool
binaries (`rust-tools-cache.yml`), and direct CLI usage on self-hosted
runners driven by `ucache.toml` (`direct-cli.yml`), and a multi-language
monorepo splitting independent caches by component (`monorepo.yml`).

## Fingerprints

SHA-256 over the key namespace, OS/arch, and — for every declared file in
sorted order — its normalized path and contents. Declaration order and
duplicates never change the result; any content change does. Missing
reference files are an explicit error (`--allow-missing` hashes their
absence instead). The backend cache key is
`<key>-<os>-<arch>-<fingerprint>`, sent to backends with the constant
format version `ucache-archive-v2`. The declared path list is *not* part
of the version: the archive metadata records exactly which paths were
saved and restore installs those, so adding or removing a declared path
no longer invalidates entries saved under the same fingerprint.
(Entries saved with the previous path-derived version simply miss once
and then re-save.)

## Backends

**Local** — `<cache-dir>/<cache-key>/archive.tar.gz` + `meta.json`.
Root resolution: `--cache-dir` → `$UCACHE_CACHE_DIR` →
`$XDG_CACHE_HOME/ucache` → `~/.cache/ucache` → `./.ucache-cache`.
Purpose: deterministic tests and persistent self-hosted runners inside
GitHub Actions — not a promoted end-user surface outside Actions.

**GitHub Actions** — the runner's artifactcache protocol directly
(`{base}_apis/artifactcache/`, Bearer `ACTIONS_RUNTIME_TOKEN`): lookup,
reserve, chunked `PATCH` uploads with `Content-Range`, commit. Keys are
immutable server-side; concurrent saves of the same key resolve to exactly
one stored entry. Scope/branch visibility is whatever the service grants
the job token — entries are not assumed shareable across branches or PRs.
The shipped actions delegate the transfer to the official
`actions/cache` steps; the binary's own `restore`/`save` commands speak
this protocol directly when invoked from a process that actually
received the credentials.
Auto-detection falls back to the local backend only outside GitHub
Actions: inside Actions, an *implicit* local backend (cache-service
credentials reach only action entry processes, never `run:` steps) is
an error rather than a silent local cache — pass `--backend local`
explicitly if that is intended on a persistent runner.

There are deliberately only these two backends.

## Integrity and safety

Archives are gzipped tarballs with permissions preserved, symlinks stored
as symlinks (never followed), empty directories kept, and exclusion globs
pruned during the walk. Every archive embeds `ucache-meta.json` (key,
fingerprint, declared paths, SHA-256 per file); local entries also carry
the whole-archive SHA-256. Restore verifies the whole archive (locally),
each file's checksum, and the metadata against the requested fingerprint
**before** installing anything via a staging directory — a corrupt or
incompatible entry fails with the destinations untouched. That
verification applies to the binary's restore/save path; the composite
actions delegate transfer to `actions/cache`, where the fingerprint key
is the integrity boundary instead of embedded per-file metadata.

## Framework notes (Coconsole validation)

`ucache` is built declaratively on
[coconsole](https://github.com/ailuracollective/coconsole) (pinned by
commit rev in `Cargo.toml`; `#[command]` + `#[derive(Args)]` leaves,
JSON-capable `CommandOutput` types behind the framework `--json` layer,
its error/exit-code conventions). Two limitations were found and worked
around minimally: `coconsole-config` is still a scaffold with no loading
API (so `ucache.toml` parsing uses `toml`+serde here), and `Args` groups
cannot nest (so common flags are declared flat per command). The shipped
actions are composites delegating the transfer to the official
`actions/cache` restore/save steps while the binary computes the
fingerprint key: cache-service credentials are injected only into
JavaScript action entry processes, never into composite `run:` steps
(verified empirically), and those official steps are JavaScript actions.
The binary's own restore/save commands speak the same protocols
directly when invoked from a process that actually received the
credentials; outside GitHub Actions that is not a supported workflow.

## Releasing (maintainers)

Bump `version` in `Cargo.toml`, commit, then tag: `git tag v0.1.0`.
The release workflow tests the crate, builds six native binaries on
per-OS runners (`ucache-{linux,darwin,windows}-{amd64,arm64}`, `.exe` on
Windows), generates `checksums.txt`, and publishes the GitHub Release.
Consumer actions only ever execute a published, checksum-verified binary
matching their pinned tag (or `latest`).

## License

MIT — see [LICENSE](LICENSE).
