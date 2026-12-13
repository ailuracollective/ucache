# Evaluating Coconsole through ucache

`ucache` was built as a real-world validation exercise for Coconsole
(<https://github.com/ailuracollective/coconsole>, consumed pinned by rev
`11b3580489625e19796802d72567f034e606e8ee` since 2026-12-13; originally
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
| JSON / machine output | **Strong** | Works beautifully (global `--json`, one JSON document); a consumer-facing example now ships at the facade root (`crates/coconsole/examples/getting_started.rs`, #81). Output-write failures are now classified per stream: a broken stdout pipe exits 141, other stdout failures exit 1 folded into the machine error document (#56; pinned in `tests/output_failure.rs`). |
| Custom output types | **Strong** | Since #79 the `CommandOutput` derive also emits the `NativeValue` preservation impl, so a derived type is directly returnable from a handler. The manual `impl_json_output!` macro this codebase carried is deleted (it is now a duplicate-impl error). |
| Configuration | **Missing** | `coconsole-config` is still a scaffold ("no loading API implemented yet", now stated plainly upstream, #76). `ucache.toml` parsing lives in `src/support/config.rs` on `toml`+serde. |
| Args composition | **Weak** | Nested `#[args]` groups are still rejected ("nested Args groups are not supported"), so common flags are declared flat in every command — deliberate duplication. The documented single-declaration path, a `#[cli(globals = …)]` group with `#[globals]` opt-in (#76), was probed on 2026-12-13 and **not** adopted: the collision validation forces every leaf to opt in (fingerprint would have to widen to the full flag set, `--backend` included and ignored), and global flags are accepted-but-ignored on non-opted leaves (`asset-name --config …` exits 0), which breaks this CLI's strict usage-error contract. Revisit if the framework can reject globals per leaf. |
| Packaging / versioning | **Weak** | Workspace is still `publish = false`, crates are `0.0.0`: consumers must pin a full git rev. Upstream now documents the full-SHA pin as the intended path until a first release (#76) and declares a consumer MSRV of Rust 1.91 (#80), mirrored in this crate's `rust-version`. No semver signal, no crates.io docs.rs surface yet. |
| Documentation | **Improved** | Consumer example at the facade root (#81) and documented parent-module registration pattern (#77). The facade README is still revised in place, but the learning path no longer starts in framework tests for the common cases. |

## Friction log (in the order we hit it)

1. **Consumption**: a `publish = false` workspace means the only way in is
   `git = "https://github.com/ailuracollective/coconsole", rev = "…"`.
   Workable, but every consumer repeats the pin-and-pray bump ritual.
2. **JSON outputs**: ~~the derive advertises JSON capability, yet handlers
   returning `Result<MyOutput, CommandError>` fail with
   `NativeReturn`/`NativeValue` errors~~ **Resolved upstream (#79)**:
   the derive now emits the preservation impl; bumping the pin made
   our manual macro a duplicate-impl error, exactly as upstream
   pins with a trybuild fixture. Macro removed, no consumer change.
3. **Macro-generated modules are private**: ~~registering from a parent
   module trips `private_interfaces`~~ **Resolved upstream (#77)**:
   the generated typed accessor now follows the handler's visibility,
   so flag/output types keep natural (private) visibility. The
   `pub(crate)` widening workaround is removed from every command.
4. **No Args nesting**: shared flag groups cannot compose; the error is
   clear, the duplication is ours. Nesting is still unsupported, but
   upstream now documents the `#[cli(globals = …)]` single-declaration
   path (#76). Probed and deliberately not adopted (see scorecard):
   accepted-but-ignored globals on utility leaves and forced
   widening of `fingerprint` cost more than the duplication saves.
5. **Config crate is a placeholder**: its description now says plainly
   "no loading API implemented yet" (#76) — honest, still unimplemented.
6. **Edition/toolchain coupling**: ~~consumers implicitly need a very
   recent toolchain~~ **Declared upstream (#80)**: consumer MSRV is
   Rust 1.91 (`rust-version` in every crate, proven in CI), now also
   declared in this crate's manifest. The framework workspace itself
   remains edition 2024.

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

**Update 2026-12-13 (rev `11b3580`): 7/10.** Custom outputs went from
"hand-written glue through `__internal`" to one derive away, and the
registration-visibility and toolchain frictions are resolved; the
consumer example and the documented distribution/MSRV guidance close
most of the discovery gap. What remains is the packaging story
(no versioned crates yet), `coconsole-config`, and an Args story that
does not force accepted-but-ignored flags onto leaves that never
opted in.

## Revisión 2026-12-12

Branch protection enabled on `main` (PR required, status checks
required, force pushes off; admins may bypass). This PR is the live
verification of that gate.

## Revisión 2026-12-13

Pin actualizado de `9ef6f96` a `11b3580` (HEAD de `main` al momento
del bump). Aprovechado: el derive emite `NativeValue` (#79 — la macro
manual `impl_json_output!` se eliminó; reproducía el error E0119 de
impls duplicadas antes de retirarla), la visibilidad de los tipos
flag/output volvió a privada (#77 — fuera el `pub(crate)`), el MSRV
declarado 1.91 se refleja en `rust-version` (#80), y el manejo de
fallos de salida por stream (#56) queda fijado en
`tests/output_failure.rs` (broken pipe → 141, ENOSPC → 1 con el
diagnóstico plegado en el documento de error en modo máquina).
Evaluado y NO adoptado: el grupo `#[globals]` (#76, solo documentado
en este rango; el mecanismo ya existía en la rev anterior) — ver la
fila de Args composition en la scorecard con la evidencia del
sondeo (aceptado-pero-ignorado en `asset-name`, colisión que obliga
a ensanchar `fingerprint`). La verificación diferencial contra el
binario anterior (help de todas las commands, texto/JSON, errores de
uso) no muestra cambios fuera del exit 141 del broken pipe.
