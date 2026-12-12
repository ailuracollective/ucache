# Evaluating Coconsole through ucache

`ucache` was built as a real-world validation exercise for Coconsole
(<https://github.com/ailuracollective/coconsole>, consumed pinned by rev
`9ef6f964fdb6bcb37901a3a3a52044932df94b72`). This note records what the
framework made easy, what fought back, and what we would ask for first —
with evidence from this codebase so the claims stay checkable.

## Scorecard

| Area | Verdict | Evidence in ucache |
| --- | --- | --- |
| Declarative commands | **Strong** | `#[command]` + `#[derive(Args)]` leaves in `src/commands/*` read as declarations; help text comes from the same attributes. |
| App assembly | **Strong** | `Application::new("ucache").version(..).commands(..).run()` in `src/commands/mod.rs` — no manual argv parsing anywhere. |
| Help / version | **Strong** | Generated `--help`/`--version` per app and leaf; zero code spent on them. |
| Error & exit-code model | **Strong** | `invalid_usage` → 2 and `general` → 1 map exactly onto the CLI contract (`src/commands/mod.rs::command_error`); parse errors are framework-owned. |
| Sync execution | **Strong** | No Tokio needed; the synchronous facade is a first-class path, not a fallback. |
| JSON / machine output | **Weak discovery, strong result** | Works beautifully once found (global `--json`, one JSON document), but the recipe is buried in framework *tests*, not consumer docs. See friction #2. |
| Custom output types | **Weak** | `#[derive(CommandOutput)] #[coconsole(json)]` does not emit the `NativeValue` impl the handler bound requires; the compiler error points into `__internal` trait files. We implement the seam manually per output type. |
| Configuration | **Missing** | `coconsole-config` is a one-line scaffold ("Configuration scaffold."). `ucache.toml` parsing lives in `src/support/config.rs` on `toml`+serde. |
| Args composition | **Weak** | Nested `#[args]` groups are rejected ("nested Args groups are not supported"), so common flags are declared flat in every command — deliberate duplication. |
| Packaging / versioning | **Weak** | Workspace is `publish = false`, crates are `0.0.0`: consumers must pin a full git rev forever. No semver signal, no crates.io docs.rs surface. |
| Documentation | **Weak** | The facade README is mostly workspace plans. Learning paths were: clone the repo, read `crates/coconsole/tests/*` and `coconsole-testing/examples/complex_cli.rs`. |

## Friction log (in the order we hit it)

1. **Consumption**: a `publish = false` workspace means the only way in is
   `git = "https://github.com/ailuracollective/coconsole", rev = "…"`.
   Workable, but every consumer repeats the pin-and-pray bump ritual.
2. **JSON outputs**: the derive advertises JSON capability, yet handlers
   returning `Result<MyOutput, CommandError>` fail with
   `NativeReturn`/`NativeValue` errors referencing `coconsole::__internal`
   files in the cargo git checkout. The sanctioned pattern (manual
   `NativeValue` impl via `normalize_command_output_preserved`) exists
   only in framework tests (`crates/coconsole/tests/machine_output.rs`).
3. **Macro-generated modules are private**: registering from a parent
   module needs a `pub use self::<cmd>::COMMAND;` re-export, which then
   trips `private_interfaces` on the flag/output types (`pub(crate)`
   structs as the workaround).
4. **No Args nesting**: shared flag groups cannot compose; the error is
   clear, the duplication is ours forever.
5. **Config crate is a placeholder**: its description promises support
   the crate does not ship.
6. **Edition/toolchain coupling**: the workspace is edition 2024 +
   resolver 3, so consumers implicitly need a very recent toolchain.

None of these blocked the project; all of them cost source-diving time
that consumer-facing docs or small API additions would eliminate.

## What we would ask for first (priority order)

1. **Publish versioned crates** (even `0.1.0`) so consumers pin semver,
   get docs.rs, and bumps are deliberate `cargo update`s.
2. **Make the derive emit `NativeValue`** (or promote the trait out of
   `__internal` with a documented recipe). Custom outputs are the
   framework's main extensibility story — they should be one derive away.
3. **A consumer-facing example at the facade root** (`examples/` next to
   the crate README): one sync app with subcommands, a JSON output, and
   an error path, built against the published API only.
4. **Flattened/shared Args**: support `#[args]` composition or a
   `#[command(common = …)]` so app-wide flags don't duplicate per leaf.
5. **Either implement `coconsole-config` loading or drop the crate** so
   its existence doesn't mislead adopters evaluating config support.

## Verdict

For a simple sync CLI, authoring the command surface itself was genuinely
declarative and fast — the generated help, version, JSON layer, and exit
codes are real leverage. Everything beyond that core (custom outputs,
config, distribution) currently requires reading the framework's own
tests as documentation. **Overall: 6/10 today** — adoptable for internal
tools with a pinned rev; not yet recommendable for published, stable
distribution until the crates are versioned and the output recipe is
documented. The bones are good; the last mile is packaging and docs.

## Revisión 2026-12-12

Branch protection enabled on `main` (PR required, status checks
required, force pushes off; admins may bypass). This PR is the live
verification of that gate.
