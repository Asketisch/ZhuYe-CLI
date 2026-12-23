# ZhuYe-CLI

<p align="center"><img src="res/main.jpg" alt="Official ZhuYe logo" width="1024"></p>

<p align="center">“折烛夜一花，倾与二君子尝。”<br><sub>——《纂异记·嵩岳嫁女》</sub></p>

<p align="center">
  <a href="README.md">中文</a> · <b>English</b>
</p>

<p align="center">
  <a href="https://github.com/Asketisch/ZhuYe-CLI/actions/workflows/ci.yml"><img src="https://github.com/Asketisch/ZhuYe-CLI/actions/workflows/ci.yml/badge.svg" alt="CI status"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-Apache--2.0-blue?style=flat-square" alt="License: Apache-2.0"></a>
  <a href="#supported-platforms--architectures"><img src="https://img.shields.io/badge/platform-macOS%20%7C%20Linux%20%7C%20Windows-2ea44f?style=flat-square" alt="Supported platforms"></a>
  <a href="#supported-platforms--architectures"><img src="https://img.shields.io/badge/arch-x86_64%20%7C%20arm64-2ea44f?style=flat-square" alt="Supported architectures"></a>
  <a href="https://github.com/Asketisch/ZhuYe-CLI/releases/latest"><img src="https://img.shields.io/github/downloads/Asketisch/ZhuYe-CLI/total?style=flat-square&label=release%20downloads" alt="Release total downloads"></a>
  <a href="https://github.com/Asketisch/ZhuYe-CLI/stargazers"><img src="https://img.shields.io/github/stars/Asketisch/ZhuYe-CLI?style=flat-square&label=stars" alt="GitHub Stars"></a>
</p>

An interactive terminal client for ZhuYe (烛夜), designed for terminal-based AI agent workflows, built on [ratatui](https://github.com/ratatui-org/ratatui).

This repository contains **only the TUI presentation layer** (`zhuye-cli` crate). The agent core engine (AgentThread, StateGraph, tools, protocol, …) is provided by [ZhuYe](https://github.com/Asketisch/ZhuYe) and consumed via a **git submodule**.

## Core Capabilities

| Capability | What It Does | Details |
|---|---|---|
| **Native Terminal UI** | A ratatui-based TUI: streaming replies and tool calls rendered live, CJK-aware line wrapping, markdown rendering, themes and key bindings, and an alternate-screen fullscreen mode; engine events are reduced to UI state through a single conversion boundary | [Architecture](docs/architecture.en.md) |
| **Slash Commands & Pickers** | `/` opens the command list: model and reasoning-effort switching, Plan mode, goals and timed loops, session fork / rewind, context compaction, and change review, plus management panels for MCP / skills / plugins / hooks | [Slash Commands & Keys](docs/slash-commands.en.md) |
| **TUI and Headless in One Binary** | No subcommand launches the TUI; 26 subcommand groups (`exec` / `serve` / `mcp-serve` / `eval` / `capabilities` / `session` / `traces` / `plugin` / `mcp`, …) run headlessly and exit when done, ready for scripts and CI | See “CLI Subcommands” below |
| **Resumable, Traceable Sessions** | Sessions are persisted as JSONL; resume with `-c` / `-r N` / `--resume`, branch and rewind with `/fork` and `/rewind`, and search, export, and audit offline via the `session` / `traces` subcommands | [Configuration](docs/configuration.en.md) |
| **Extensions Track the Engine** | Plugins (including one-command install of prebuilt standalone plugins), skills, MCP, LSP, and hooks share one configuration surface and CLI; new engine capabilities arrive with each submodule bump, with experimental features fully enabled | See “Prebuilt Plugins” below |
| **Behavior-Level Test Gates** | A capability coverage layer drives the real binary over a pty and asserts what the user actually sees and what lands on disk; a mechanical diff between declared and tested slash commands turns CI red when a command ships untested | [Coverage Matrix](tests/COVERAGE.md) |

## Family Projects

| Project | Description | Repository |
|---|---|---|
| ZhuYe | AI agent runtime framework | https://github.com/Asketisch/ZhuYe |
| ZhuYe-Desktop | A cross-platform desktop ZhuYe harness | https://github.com/Asketisch/ZhuYe-Desktop |
| ZhuYe-Plugins | Standalone binary plugins and WASM examples (published via floating `catalog` index) | https://github.com/Asketisch/ZhuYe-Plugins |

## Supported Platforms & Architectures

| Platform | Prebuilt Package ([Releases](https://github.com/Asketisch/ZhuYe-CLI/releases)) | OS Sandbox |
|---|---|---|
| **macOS** Apple Silicon (`arm64`) | `zhuye-cli-<version>-arm64-apple-darwin.tar.gz` | Full **Seatbelt** sandbox |
| **macOS** Intel (`x86_64`) | `zhuye-cli-<version>-x86_64-apple-darwin.tar.gz` | Full **Seatbelt** sandbox |
| **Linux** `x86_64` | `zhuye-cli-<version>-x86_64-unknown-linux-gnu.tar.gz` (glibc ≥ 2.34) | **Landlock ABI v3** sandbox (kernel ≥ 6.2 with the Landlock LSM enabled) |
| **Windows** `x86_64` | `zhuye-cli-<version>-x86_64-pc-windows-msvc.zip` | Native execution; **bash OS file/network sandbox not yet wired**; CI `test (windows)` is currently experimental (see `tests/COVERAGE.md` D33) |

Prebuilt packages are built in parallel on the four targets above by CI on every `v*` tag. Each package contains the binary, `LICENSE`, and `README.txt`; extract it and put the binary on your `PATH`:

```bash
tar xzf zhuye-cli-<version>-<triple>.tar.gz          # On Windows, extract the .zip
install -m 0755 zhuye-cli-<version>-<triple>/zhuye-cli /usr/local/bin/zhuye-cli
zhuye-cli --help
```

- **Other systems and architectures** (e.g. Linux `arm64`, Windows `arm64`): build from source with **Rust 1.89+** (edition 2024) via `make build`, or cross-compile and package with `./scripts/build.sh --dist --target=<triple>`.
- **Sandboxing** is provided by the ZhuYe engine; see the [configuration reference](docs/configuration.en.md) for switches and settings.

## Prebuilt Plugins

Since ZhuYe v0.1.28, all standalone binary plugins live in [ZhuYe-Plugins](https://github.com/Asketisch/ZhuYe-Plugins), released independently as `<plugin>-v<version>` and indexed by the floating `catalog` Release (`plugins-index.json`). This CLI resolves the host archive from the catalog index, verifies checksums, and installs it:

```bash
zhuye-cli plugin install kms             # bare name = resolve from ZhuYe-Plugins catalog index, verify SHA256SUMS.txt, install
zhuye-cli plugin install-release shell   # explicit subcommand; supports --repo / --tag / --triple / --api-base / --scope
zhuye-cli plugin enable kms@inline       # enable (writes ~/.zhuye/config.toml); loaded when the TUI starts
```

| Plugin | Description | Distribution |
|---|---|---|
| **kms** | Local Markdown knowledge base (multi-wiki pagination, grep search, dream) | ZhuYe-Plugins standalone Release |
| **shell** | Resident shell session pool (background processes, incremental output, stdin, kill) | ZhuYe-Plugins standalone Release |
| **git-tools** | Git workflow helpers (branch/PR/diff probing, checkpoint snapshots, auto-checkpoint) | ZhuYe-Plugins standalone Release |
| **computer-use** | Screen capture, mouse, and keyboard control (xcap + enigo; on macOS grant Screen Recording and Accessibility permissions) | ZhuYe-Plugins standalone Release |
| **memory-distill** | On-device GGUF memory distillation and two-stage semantic consolidation (recommended: LFM2.5-350M-GGUF) | ZhuYe-Plugins standalone Release |
| **code-search** / **browser** | Code index search and browser control extensions | ZhuYe-Plugins (per index `hosts` / platform matrix) |

- Every remote install requires `SHA256SUMS.txt` (missing manifest, duplicate digests, or mismatches fail closed) and cross-checks the archive manifest `name` with automatic rollback on mismatch. Set `ZHUYE_GITHUB_TOKEN` to raise GitHub API limits, `ZHUYE_PLUGIN_REPO` / `--repo` to override the repo, and `ZHUYE_PLUGIN_API_BASE` / `--api-base` to override the API base.
- You can also download the `.tar.gz` manually and install it with `zhuye-cli plugin install <archive>.tar.gz`; extract Windows `.zip` archives before installing the directory.
- See [ZhuYe-Plugins](https://github.com/Asketisch/ZhuYe-Plugins) for the authoritative plugin catalog and platform matrix.

## Repository Layout

```
ZhuYe (core engine, provided as submodule)
  └─ crates/{protocol,abilities,resources,orchestration,integrations,runtime}
  └─ core (zhuye_core, AgentThread + StateGraph)

ZhuYe-CLI (this repo)  ──submodule──► ZhuYe
  └─ crates/zhuye-cli (ratatui UI + event loop)
  └─ zhuye-cli binary (terminal entry point)
```

## Quick Start

> Requirements: building from source needs **Rust 1.89+** (edition 2024; `rust-toolchain.toml` pins stable, and the MSRV is declared as `rust-version` in the root `Cargo.toml`). To use a prebuilt package instead, see [Supported Platforms & Architectures](#supported-platforms--architectures).

### 1. One-Minute Offline Run

No network, no quota: launch the TUI with the built-in mock provider.

```bash
# 1. Clone (with submodules)
git clone --recursive https://github.com/Asketisch/ZhuYe-CLI.git
cd ZhuYe-CLI

# 2. Build
make build

# 3. Start with the mock model from an empty directory (reads no API key; replies with fixed text)
CLI="$PWD/target/release/zhuye-cli"
mkdir -p /tmp/zhuye-demo && cd /tmp/zhuye-demo
ZHUYE_MODEL=mock/mock-1 "$CLI"
```

> **Why an empty directory**: before a turn wraps up, the verification Stop hook (enabled by default) runs the project's verification command — which can be heavy inside a code repository (in this repository, `cargo test`). The headless form works offline the same way, emitting events as a JSONL stream on `stdout` and logs on `stderr`:
>
> ```bash
> ZHUYE_MODEL=mock/mock-1 "$CLI" exec "hello"
> ```

### 2. Configure an LLM provider (pick one)

```bash
#    Option A: environment variable (env fallback for groups id = "anthropic" / "openai")
export ANTHROPIC_API_KEY=sk-ant-...
#    Option B: declare [[model_group]] in ~/.zhuye/config.toml (the v2 single
#    access unit; legacy [anthropic]/[openai] sections migrate on load —
#    see docs/configuration.en.md)
```

### 3. Run

```bash
make run
# or directly:
./target/release/zhuye-cli
```

`make install` (or `./scripts/install.sh --local`) puts the binary on your `PATH`.

## TUI Command-Line Flags

With no subcommand, the binary launches the TUI. Common flags (see `zhuye-cli --help` for the full list):

```bash
zhuye-cli [--cwd PATH] [--prompt TEXT] [--agent NAME] [--prompt-profile NAME]
            [-i PATH]... [--plugin PATH]... [--disable-plugin ID]...
            [--plugin-profile standard|pure] [-c] [-r N] [--resume ID]
            [--plan-mode | --full-auto] [--fullscreen] [--auto-root]
            [--ephemeral-tasks] [--ephemeral-teams]

# Examples
zhuye-cli --prompt "refactor this module for me"         # launch with an initial prompt
zhuye-cli --agent reviewer --prompt "review current branch" # select an agent profile + prompt
zhuye-cli --prompt-profile concise                       # activate a prompt-profile layer
zhuye-cli -i ./diagram.png --prompt "analyze diagram"    # attach an image at launch (or pre-stage in composer)
zhuye-cli --plugin ./my-plugin                           # load an extra local plugin directory
zhuye-cli --disable-plugin plan-mode                     # disable a bundled plugin by id (repeatable)
zhuye-cli --plugin-profile pure                          # pure preset (core essentials + whitelisted only; alias --profile)
zhuye-cli --resume sess_abc123                           # resume a specific session
zhuye-cli -c                                             # continue the last session
zhuye-cli -r 2                                           # resume the 2nd most recent session
zhuye-cli --plan-mode                                    # start in Plan mode
zhuye-cli --full-auto                                    # full-auto mode (Bubble, auto-approves non-critical ops; alias --yolo)
zhuye-cli --fullscreen                                   # alternate-screen fullscreen (also ZHUYE_CLI_FULLSCREEN=1)
zhuye-cli --cwd /path/to/project                         # set the working directory
```

## In-TUI Slash Commands

Type `/` to open the command list. Frequently used commands:

| Command | Description |
|------|------|
| `/model` | Switch model and reasoning strength |
| `/status` / `/usage` | View session config / token usage |
| `/plan` | Enter Plan mode (draft plan first, then approve and execute) |
| `/goal` | Set / view a long-running task goal |
| `/loop <secs> <cmd>` | Repeat a command at an interval (`/loop stop` to cancel) |
| `/fork [name]` | Open the fork/rewind picker or fork immediately with a branch name |
| `/rename <name>` | Rename the current session |
| `/resume` / `/archive` / `/delete` | Resume / archive / delete sessions |
| `/compact [focus]` | Compact the context (optional focus instructions, e.g. `/compact focus on auth`) |
| `/review` | Review the current diff |
| `/mcp` / `/skills [reload]` / `/plugins` / `/hooks` | Manage extensions (`/hooks ls\|enable\|disable <name>`) |
| `/memories` / `/agent` / `/side` | Inspect memory scopes, agent profiles, and side conversations (`/side ls\|cancel`) |
| `/title [name\|reset]` / `/debug-config` | Show/set terminal title / inspect redacted runtime config and state |
| `/theme` / `/keymap` / `/vim` | Appearance and key bindings |
| `/quit` | Exit |

## CLI Subcommands

When invoked with a subcommand, the binary runs headlessly and exits without entering the TUI. All 26 engine command groups are wired:

- **Execution & Lifecycle**: `exec` (non-interactive run), `serve` (HTTP API server), `mcp-serve` (stdio read-only MCP Server), `eval` (`score`/`scenario`/`vcr-check`), `capabilities` (protocol wire-name inventory), `login` (API key / provider setup & check), `init` (scaffold workspace `AGENTS.md`), `update`, `version`
- **Models, Config & Security**: `models`, `config` (`show`/`get`/`set`/`unset`/`edit`/`doctor`), `secrets` (`set`/`list`/`delete`), `doctor` (incl. `--dump-config`), `security` (`audit`/`audit-verify`), `preference` (`ls`/`accept`/`reject`/`forget`)
- **Extensions & Integrations**: `plugin` (incl. `install-release` / `show` / `--scope project` / `marketplace`), `skill` (`install`/`lock`/`verify-lock`), `mcp` (incl. `auth`/`serve`), `lsp`, `hooks` (`ls`/`disable`/`enable`), `workspace` (`clone`/`ls`)
- **Orchestration & Telemetry**: `task` (incl. `team`), `pipeline` (`run`/`team`), `discussion` (`run`/`ls`), `session`, `traces`

### `session` — local session management

```bash
# List local sessions (supports --limit/-n, --model substring filter)
zhuye-cli session ls -n 20
zhuye-cli session ls --model anthropic

# Show metadata for a session + the first 5 message previews + cumulative tokens/cost
zhuye-cli session show <id-or-prefix>

# Delete a session (--yes to skip confirmation)
zhuye-cli session rm <id> --yes

# Fork a parent session's full history up to now into a new child session
zhuye-cli session fork <id> --branch my-branch
# After forking the child id is printed and the hint:
#   Resume with: zhuye-cli --resume <child_id> "..."

# Set a human-readable name (written to ~/.zhuye/sessions/_names/<id>.name)
zhuye-cli session rename <id> "my session name"

# Export to Markdown (prints to stdout without --out)
zhuye-cli session export <id>
zhuye-cli session export <id> --out session.md
```

`<id>` accepts a full UUID or the first 8-character prefix (unique match).

### `traces` — local LLM call records

```bash
# List traces (one line per session: session_id / title / calls / last / model)
zhuye-cli traces ls -n 20

# Show per-call LLM details for a session (model / latency / usage / request+response summary)
zhuye-cli traces show <id-or-prefix>
```

Data comes from `~/.zhuye/traces/model-io-sess_<session_id>.jsonl` (written by zhuye-telemetry).

### `preference` — user preference approval gate

User preferences the model observes in a session via the `preference` tool
(e.g. "likes concise answers") start as **pending: not injected, not
effective**. This command is the only confirmation entry — the model cannot
confirm itself. Confirmed (active) preferences are injected into the system
prompt of subsequent sessions.

```bash
# List all preferences and states (pending / active / rejected)
zhuye-cli preference ls

# Accept (pending → active, effective on the next turn)
zhuye-cli preference accept <key>

# Reject (the key is no longer learned)
zhuye-cli preference reject <key>

# Forget ("forget this one")
zhuye-cli preference forget <key>
```

State persists in `~/.zhuye/preferences.json` (shared by the TUI preference
tool and the injection side). The persona profile is written by hand to
`<workspace>/.zhuye/persona.toml` or `~/.zhuye/persona.toml` (workspace
takes precedence); `[active].persona = false` disables injection entirely.

## Build, Test, and Release

```bash
make build          # release build (with LTO)
make run-fast       # build and launch with release-fast (no LTO, local crate incremental only)
make test           # cargo test --workspace
make test-fast      # cargo nextest (requires cargo-nextest)
make test-suite     # full functional suite (capability coverage + Rust compile surface + coverage audit)
make test-suite-fast # capability coverage only (skips the cargo compile surface)
make test-e2e-gateway # real HTTP/SSE full-link gateway gate (local fake provider, 8 groups / 21 scenarios, zero tokens)
make coverage-audit # coverage audit: diff declared slash commands against tested ones (fails on gaps)
make verify-all     # local full sequential test run (does not trigger GitHub Actions; args via ARGS, e.g. ARGS="--dry-run")
make check-fast C=zhuye-cli   # fast type-check for a single crate
make dist           # build + package current-platform artifacts (tar.gz/zip) into dist/
make install        # install to /usr/local/bin (or ~/.local/bin, see scripts/install.sh)
make help           # list all targets
```

**Test entry points** (all test scripts live under `tests/`; see [tests/README.md](tests/README.md) for the layering):

| Script | What It Tests | Real Model? | Notes |
|---|---|---|---|
| `./tests/run_all.sh` (or `functional` / `rust` / `audit` individually) | Capability coverage + Rust compile surface + coverage audit | No (`mock/mock-1`, zero cost) | Mandatory CI gate |
| `./tests/run_all.sh e2e-gateway` | Real HTTP/SSE full link: 8 groups / 21 scenarios | No (local fake provider, zero tokens) | Also a CI gate |
| `./tests/run_all.sh live` | Full link under a real model (Plan mode / sub-agents / `/goal` / `/loop`) | Yes (needs credentials and quota) | Manual regression; skipped without `ZHUYE_LIVE=1`, no requests sent |

- `./scripts/build.sh --fast` uses the `release-fast` profile (no LTO; incremental only for `zhuye-cli`).
- Faster local loop: `ZHUYE_TEST_PROFILE=release-fast ./tests/run_all.sh functional`;
  the default and `make release-check` stay on `release` (the shipped fat-LTO binary).
- `./scripts/verify_all.sh` (= `make verify-all`) chains the entry points above together with the
  CI-equivalent compile surface, local packaging + artifact review, the Docker cross-platform checks,
  and the offline nightly items (performance / soak / version differential) into a 10-stage sequential
  run. It **does not trigger GitHub Actions and does not push tags**; use `--list` for the stages,
  `--dry-run` to preview, `--ci-only` to mirror CI only, `--no-docker` to skip the container stages.
  A failure prints a `--from <stage>` resume command; logs go to `target/verify-all/`.
- The `tests/` directory holds all test scripts (layering documented in `tests/README.md`, functional coverage matrix in `tests/COVERAGE.md`): `./tests/run_all.sh` runs the full offline suite in one shot (capability coverage layer + Rust compile surface + coverage audit), `./tests/run_all.sh e2e-gateway` exercises 8 groups / 20 full-link scenarios over real HTTP/SSE via a local multi-dialect fake provider (zero tokens), while `./tests/run_all.sh live` is the local live end-to-end suite (real LLM + real tools) for manually validating Plan mode / sub-agents / `/goal` / `/loop` end-to-end.
- The capability coverage layer drives the **real binary over a pty** and asserts what the user actually sees and what actually lands on disk; `tests/tools/coverage_audit.py` mechanically diffs "declared slash commands" against "commands under test" — add a command without a test case and CI goes red.
- The release CI (`.github/workflows/release.yml`) only triggers on a `v*` tag and builds distribution packages in parallel on macOS / Linux / Windows. Submodules must be checked out recursively.

## Upgrading the Core

ZhuYe is a submodule. To bump the core to the latest:

```bash
git submodule update --remote zhuye-agent
git add zhuye-agent
git commit -m "chore: bump zhuye-agent submodule"
```

For local joint development on the core: make changes in the ZhuYe repo → `git push` → in this repo run `git submodule update --remote`. See the "Submodule workflow" section in [CONTRIBUTING.en.md](CONTRIBUTING.en.md) for the full process (branch switching, pointer updates, joint debugging).

## Documentation

| Category | Document | Contents |
|---|---|---|
| Architecture | [docs/architecture.en.md](docs/architecture.en.md) | Architecture reference: presentation-layer modules, event loop and UiState, protocol projection, submodule engine relationship |
| Usage | [docs/slash-commands.en.md](docs/slash-commands.en.md) | Full slash-command reference (with runtime outcomes) and common TUI key bindings |
| Usage | [docs/configuration.en.md](docs/configuration.en.md) | Configuration reference: `~/.zhuye/` data directory, config.toml, CLI flags, environment variables |
| Engine | [ZhuYe docs](https://github.com/Asketisch/ZhuYe/tree/main/docs) | Engine-side reference: CLI, SDKs, configuration, plugins, tools & hooks (model routing, memory, sandbox, …) |
| Development | [docs/development.en.md](docs/development.en.md) | Development guide: builds, test layering, verification matrix |
| Development | [docs/release.en.md](docs/release.en.md) | Release process: pre-release review, CHANGELOG conventions, packaging and installation |
| Development | [tests/COVERAGE.md](tests/COVERAGE.md) | Functional coverage matrix: capability × coverage layer (Chinese) |
| Contributing | [CONTRIBUTING.en.md](CONTRIBUTING.en.md) | Contributing guide (Chinese-comment policy, submodule workflow, PR requirements) |
| Contributing | [AGENTS.md](AGENTS.md) | AI assistant project notes (source of the Chinese-comment policy and the mandatory test-script rule) |
| Records | [CHANGELOG.md](CHANGELOG.md) | Changelog |

## Community & Security

- [CONTRIBUTING.en.md](CONTRIBUTING.en.md) — How to contribute code
- [CODE_OF_CONDUCT.en.md](CODE_OF_CONDUCT.en.md) — Code of conduct
- [SECURITY.en.md](SECURITY.en.md) — Vulnerability disclosure policy
- [GitHub Issues](https://github.com/Asketisch/ZhuYe-CLI/issues) — Bug reports and feature requests

## Attribution / Third-Party Notices

This project builds on the following open-source works (full attribution in [NOTICE](NOTICE)):

- [ZhuYe](https://github.com/Asketisch/ZhuYe) — Core engine (Apache-2.0), consumed via git submodule
- [nornagon/ratatui](https://github.com/nornagon/ratatui) and [nornagon/crossterm](https://github.com/nornagon/crossterm) — Forks that expose unstable features (MIT)

## License

This project is licensed under [Apache-2.0](LICENSE). Repository: <https://github.com/Asketisch/ZhuYe-CLI>.

---

**Note on language policy**: All source-code comments, commit messages, and PR descriptions in this repository **must be written in Chinese**. This applies to contributions — please see [CONTRIBUTING.en.md](CONTRIBUTING.en.md) before opening a PR. This README is provided in English only for accessibility of the project overview.