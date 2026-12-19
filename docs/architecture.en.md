# Architecture Reference

<p align="center">  <a href="architecture.md">中文</a> · <b>English</b>  </p>

> The architecture reference for ZhuYe-CLI: repository positioning and the
> engine relationship, presentation-layer module layout, the event loop and
> UiState state machine, the protocol projection boundary, and the
> cross-workspace dependency constraints. The README covers usage; this
> document is for readers who need to understand the internals or do
> secondary development. See [configuration.md](configuration.en.md) for
> configuration and [development.md](development.en.md) for the development
> and testing workflow.

## 1. Repository Positioning: Presentation Layer + Engine Submodule

ZhuYe-CLI is ZhuYe's interactive terminal client (ratatui + crossterm), aimed
at terminal-based AI agent workflows. This repository is a **single-crate
workspace**: just `crates/zhuye-cli` (lib `zhuye_cli` + thin binary
`zhuye-cli`).

The core engine (AgentThread / StateGraph / tools / protocol) is provided by
the `zhuye-agent/` **git submodule**; this crate only handles the
presentation layer: event loop, layout, rendering, and protocol-event
adaptation.

```
zhuye-agent (core engine, submodule provider)
  └─ crates/{protocol,abilities,resources,orchestration,integrations,runtime}
  └─ core (zhuye_core, AgentThread + StateGraph)

ZhuYe-CLI (this repo)  ──submodule──► zhuye-agent
  └─ crates/zhuye-cli (ratatui UI + event loop)
  └─ zhuye-cli binary (terminal entry point)
```

Launching without a subcommand enters the TUI; subcommands such as `session`
/ `traces` take the headless path and exit when done.

## 2. Module Layout (dependencies flow top-down)

| Module | Responsibility |
|------|------|
| `src/bin/main.rs` | Thin binary: clap routing. No subcommand → TUI; 26 subcommands (`exec`/`serve`/`mcp-serve`/`eval`/`capabilities`/`login`/`init`/`mcp`/`config`/`secrets`/`doctor`/`models`/`plugin`/`skill`/`lsp`/`hooks`/`task`/`pipeline`/`session`/`traces`/`workspace`/`discussion`/`security`/`preference`/`update`/`version`) → headless, exit when done |
| `bootstrap.rs` | Loads config, builds the ModelRegistry / provider / ToolRegistry / AgentThread (delegating shared wiring to `zhuye-session`), enters the TUI |
| `tui/` + `events.rs` + `adapter.rs` | The **local** event loop, layout, the `UiEvent`/`UiState` state machine, protocol-event adaptation boundary, and `execute_slash` dispatch |
| `slash/` | Single source of truth for slash commands (`SLASH_REGISTRY`), unique parser `parse_slash`, and `--dump-slash-registry` |
| `tui_core/` | Self-contained presentation primitives (custom terminal backend, streaming history insertion, CJK wrapping, composer, etc.) |
| `history_render/` (root `history_render.rs` + directory) | History line rendering, statusline, text sanitization |
| `cli/` (session / traces / discussion / security / workspace / preference / config / doctor / hooks / init / login / lsp / mcp / mcp_serve / models / eval / capabilities / pipeline / plugin / secrets / task / update + exec/serve/skill/version routes) | Headless subcommand implementations (calling zhuye-exec / zhuye-session / zhuye-eval / zhuye-audit / zhuye-plugin / zhuye-hooks / zhuye-task / zhuye-pipeline / zhuye-secrets / zhuye-mcp / zhuye-lsp / zhuye-skills / zhuye-rollout / zhuye-telemetry / zhuye-discussion / zhuye-integration / zhuye-memory) |
| `views/`, `term/`, `utils/`, `crate_stubs/`, `compat/` | Grouped src modules: human-readable/interaction/overlay views, terminal infrastructure, helpers, `zhuye_*` engine stubs, compatibility shims |

Dependencies are strictly one-way: `tui` → `tui_core` / `adapter` / `events`
/ `history_render` / `terminal`; no module may reference `crate::tui` back.

## 3. Event Loop and the UiState State Machine

The TUI event loop is **locally single-threaded**:

- `tui/mod.rs::run_async` is the event-loop entry; `handle_event` digests
  terminal events, `handle_key` does key routing, and `draw` /
  `draw_fullscreen` render;
- `events.rs` defines `UiState` (shared mutable state), `LoopState`, and the
  pending-interaction states (`PendingApproval` / `PlanApprovalState` /
  `McpElicitationPendingState`);
- `adapter.rs` defines `UiEvent` / `UiHistoryItem` and the state reducer
  `apply_event` — engine events are reduced here into UI state changes plus
  the lines that need flushing into the scrollback;
- background tasks (`background_tasks`) are spawned / aborted on the main
  loop; abort timing is bound to turn-interruption semantics.

**bootstrap must use a `current_thread` runtime**: the forked crossterm's
`event::poll/read` bind an intra-thread lock, and under a multi-threaded
runtime poll is constantly false due to lock contention (see the comments in
`bootstrap.rs`).

## 4. Protocol Projection: the Submission / EventMsg Consumption Boundary

Only a single protocol layer sits between the TUI and the engine:

- User input is validated by the composer and submitted to `AgentThread` as a
  `Submission`;
- engine-side events (`EventMsg`) are uniformly converted into UI events in
  `tui/conversion.rs` — this is the **single** conversion boundary; conversion
  logic is not allowed to scatter into `handle_key` / `draw`;
- the assistant message persisted for a conversation turn is the reply of the
  **last round**: one user submission triggers multiple model calls inside
  the engine, and streaming intermediate states are not persisted.

Evolution of the wire protocol (Submission / Op / EventMsg) belongs to the
engine repository; this repository only does consumer-side adaptation.

## 5. Cross-Workspace Dependency Constraints

- **Cargo does not support nested workspaces**: the core crates are not
  listed in this repository's `workspace.members`; they are consumed via
  `path` dependencies only. The core crates inherit many dependencies with
  `workspace = true`, which resolve against **this repository's** root
  `[workspace.dependencies]` — that section must therefore declare every
  zhuye-* and external dependency the core references; when upgrading the
  submodule or adding core crate dependencies, mirror the declarations.
- **ratatui/crossterm are the nornagon forks** (pinned revs via
  `[patch.crates-io]` in the root `Cargo.toml`), relying on unstable
  features absent from the official releases (`scrolling-regions`,
  `unstable-backend-writer`, `rendered-line-info`, `WidgetRef`,
  `event-stream`, `bracketed-paste`); do not switch back to the crates.io
  official versions.
- `tui_core/` is a self-contained set of presentation primitives owned by
  this repository; third-party origins and licenses are listed in
  [NOTICE](../NOTICE).

For the engine-side layered architecture (the six-layer crate organization,
StateGraph transitions) see the submodule's
[zhuye-agent/docs/architecture/architecture.en.md](../zhuye-agent/docs/architecture/architecture.en.md).

## 6. Build Profile Strategy

The sweet spot is "incremental compilation only for this repo's own crate, with
a hard disk ceiling": fast recompiles after an edit without unbounded cache
growth.

- `[profile.release]`: fat LTO + `codegen-units = 1` + `panic = "abort"` +
  `strip = "symbols"`, for release distribution. `panic = "abort"` pairs with
  the global panic hook that restores the terminal before the process exits
  (see `term/terminal.rs`).
- `[profile.dev]`: the root profile keeps `incremental = false`; incremental
  compilation is enabled **only** for `zhuye-cli` via
  `[profile.dev.package.zhuye-cli]`, with `debug = "line-tables-only"` so panic
  traces still have file:line. Why inverted: Cargo's `incremental` is a
  profile-wide switch that covers both workspace members and path dependencies,
  and the engine crates from the `zhuye-agent` submodule are automatically
  absorbed as workspace members — the `"*"` package wildcard does **not** match
  members. So "turn it on globally, exclude dependencies via `*`" cannot work;
  the root must stay off and the local crate opted in by name. Result: only a
  handful of `zhuye-cli` incremental units exist; engine and registry crates
  produce no incremental directories and keep hitting the shared sccache.
- `[profile.test]`: same effective settings as dev (`debug = "line-tables-only"`,
  `codegen-units = 256`, incremental likewise only for `zhuye-cli` — package
  overrides are not inherited from dev). Keeping dev and test aligned lets
  `cargo build` and `cargo test` share dependency artifacts.
- `[profile.release-fast]`: no LTO, `opt-level = 2`, incremental likewise only
  for `zhuye-cli`; for fast local iteration (`scripts/build.sh --fast`,
  `make run-fast`), with artifacts in `target/release-fast/`.
- `[profile.*.package."*"] debug = 0`: no DWARF for external dependencies.

**The disk ceiling** is enforced by `make gc` in the root `Makefile` (Cargo does
not garbage-collect build directories): under each `incremental/`, unit
directories are accumulated newest-first by mtime, and everything past
`GC_INC_MAX_MB` (2000 by default; measured steady state here is 1.6 GB / 14
units, including a second set of check units from clippy). Recently used units survive so
the next build after an edit is still incremental; orphaned units from hash
changes are oldest and evicted first. `make gc DRY_RUN=1` only lists what would
be deleted; `make gc-release` drops only release-family build units.

**Never set `CARGO_INCREMENTAL=1` locally**: it overrides the profiles and
enables incremental for every crate including the engine crates, causing
unbounded incremental directories and an sccache error. CI does the opposite
explicitly: its workflows set `CARGO_INCREMENTAL=0` (single-shot builds gain
nothing from incremental, and neither the build dir nor rust-cache bloats).

For the full cleanup semantics (including cross-compilation roots
`target/<triple>/<profile>/`, `gc-release` and `gc-deep`) see the `gc` family of
targets in the root `Makefile`.

## 7. Further Reading

- [AGENTS.md](../AGENTS.md) —— AI-assistant working contract: module layout, key constraints, development checklist (in Chinese)
- [configuration.md](configuration.en.md) —— data directory, CLI flags, environment variables
- [development.md](development.en.md) —— builds, test layering, verification matrix
- [zhuye-agent/docs/architecture/architecture.en.md](../zhuye-agent/docs/architecture/architecture.en.md) —— engine-side architecture reference (external link, submodule)
