# ZhuYe-CLI

<p align="center">“折烛夜一花，倾与二君子尝。”<br><sub>——《纂异记·嵩岳嫁女》</sub></p>

<p align="center">
  <a href="README.md">中文</a> · <b>English</b>
</p>

[![CI](https://github.com/Asketisch/ZhuYe-CLI/actions/workflows/ci.yml/badge.svg)](https://github.com/Asketisch/ZhuYe-CLI/actions/workflows/ci.yml)
[![License](https://img.shields.io/badge/license-Apache--2.0-blue.svg)](LICENSE)
[![Rust](https://img.shields.io/badge/rust-1.89%20%7C%20edition%202024-orange.svg)](Cargo.toml)

An interactive terminal client for ZhuYe (烛夜), designed for terminal-based AI agent workflows, built on [ratatui](https://github.com/ratatui-org/ratatui).

<p align="center"><img src="res/main.jpg" alt="烛夜官方 logo" width="1024"></p>
This repository contains **only the TUI presentation layer** (`zhuye-cli` crate). The agent core engine (AgentThread, StateGraph, tools, protocol, …) is provided by [ZhuYe](https://github.com/Asketisch/ZhuYe) and consumed via a **git submodule**.

## Family Projects

| Project | Description | Repository |
|---|---|---|
| ZhuYe | AI agent runtime framework | https://github.com/Asketisch/ZhuYe |
| ZhuYe-Desktop | A cross-platform desktop ZhuYe harness | https://github.com/Asketisch/ZhuYe-Desktop |

## Repository Layout

```
ZhuYe (core engine, provided as submodule)
  └─ crates/{protocol,abilities,resources,orchestration,integrations,runtime}
  └─ zhuye-core (AgentThread + StateGraph)

ZhuYe-CLI (this repo)  ──submodule──► ZhuYe
  └─ crates/zhuye-cli (ratatui UI + event loop)
  └─ zhuye-cli binary (terminal entry point)
```

## Quick Start

```bash
# 1. Clone (with submodules)
git clone --recursive https://github.com/Asketisch/ZhuYe-CLI.git
cd ZhuYe-CLI  # 仓库目录名以实际 clone 为准

# 2. Build
make build

# 3. Configure an LLM provider (pick one)
#    Option A: environment variable (env fallback for groups id = "anthropic" / "openai")
export ANTHROPIC_API_KEY=sk-ant-...
#    Option B: declare [[model_group]] in ~/.zhuye/config.toml (the v2 single
#    access unit; legacy [anthropic]/[openai] sections migrate on load —
#    see docs/configuration.en.md)

# 4. Run
make run
# or directly:
./target/release/zhuye-cli
```

The Rust toolchain is pinned by `rust-toolchain.toml` (stable, edition 2024; MSRV 1.89 is declared as `rust-version` in the root `Cargo.toml`).

## TUI Command-Line Flags

With no subcommand, the binary launches the TUI. Common flags (see `zhuye-cli --help` for the full list):

```bash
zhuye-cli [--cwd PATH] [--prompt TEXT] [--agent NAME] [--prompt-profile NAME]
            [-i PATH]... [--plugin PATH]... [-c] [-r N] [--resume ID]
            [--plan-mode | --full-auto] [--fullscreen] [--auto-root]
            [--ephemeral-tasks] [--ephemeral-teams]

# Examples
zhuye-cli --prompt "refactor this module for me"         # launch with an initial prompt
zhuye-cli --agent reviewer --prompt "review current branch" # select an agent profile + prompt
zhuye-cli --prompt-profile concise                       # activate a prompt-profile layer
zhuye-cli -i ./diagram.png --prompt "analyze diagram"    # attach an image at launch (or pre-stage in composer)
zhuye-cli --plugin ./my-plugin                           # load an extra local plugin directory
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

When invoked with a subcommand, the binary runs headlessly and exits without entering the TUI. All 23 engine command groups are wired:

- **Execution & Lifecycle**: `exec` (non-interactive run), `serve` (HTTP API server), `login` (API key / provider setup & check), `init` (scaffold workspace `AGENTS.md`), `update`, `version`
- **Models, Config & Security**: `models`, `config` (`show`/`get`/`set`/`unset`/`edit`/`doctor`), `secrets` (`set`/`list`/`delete`), `doctor` (incl. `--dump-config`), `security` (`audit`), `preference` (`ls`/`accept`/`reject`/`forget`)
- **Extensions & Integrations**: `plugin` (incl. `marketplace`), `skill`, `mcp`, `lsp`, `hooks` (`ls`/`disable`/`enable`), `workspace` (`clone`/`ls`)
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
make test           # cargo test --workspace
make test-fast      # cargo nextest (requires cargo-nextest)
make test-suite     # full functional suite (capability coverage + Rust compile surface + coverage audit)
make test-suite-fast # capability coverage only (skips the cargo compile surface)
make test-e2e-gateway # real HTTP/SSE full-link gateway gate (local fake provider, 8 groups / 20 scenarios, zero tokens)
make coverage-audit # coverage audit: diff declared slash commands against tested ones (fails on gaps)
make check-fast C=zhuye-cli   # fast type-check for a single crate
make dist           # build + package current-platform artifacts (tar.gz/zip) into dist/
make install        # install to /usr/local/bin (or ~/.local/bin, see scripts/install.sh)
make help           # list all targets
```

- `./scripts/build.sh --fast` uses the `release-fast` profile (no LTO, faster incremental builds).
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

For local joint development on the core: make changes in the ZhuYe repo → `git push` → in this repo run `git submodule update --remote`. See the "Submodule workflow" section in [CONTRIBUTING.md](CONTRIBUTING.md) for the full process (branch switching, pointer updates, joint debugging).

## Documentation

| Document | Contents |
|------|------|
| [docs/architecture.en.md](docs/architecture.en.md) | Architecture reference: presentation-layer modules, event loop and UiState, protocol projection, submodule engine relationship |
| [docs/slash-commands.en.md](docs/slash-commands.en.md) | Full slash-command reference (with runtime outcomes) and common TUI key bindings |
| [docs/configuration.en.md](docs/configuration.en.md) | Configuration reference: `~/.zhuye/` data directory, config.toml, CLI flags, environment variables |
| [docs/development.en.md](docs/development.en.md) | Development guide: builds, test layering, verification matrix |
| [docs/release.en.md](docs/release.en.md) | Release process: pre-release review, CHANGELOG conventions, packaging and installation |
| [CONTRIBUTING.md](CONTRIBUTING.md) | Contributing guide (Chinese-comment policy, submodule workflow, PR requirements) |
| [AGENTS.md](AGENTS.md) | AI assistant project notes (source of the Chinese-comment policy and the mandatory test-script rule) |
| [CHANGELOG.md](CHANGELOG.md) | Changelog |

## Community & Security

- [CONTRIBUTING.md](CONTRIBUTING.md) — How to contribute code
- [CODE_OF_CONDUCT.md](CODE_OF_CONDUCT.md) — Code of conduct
- [SECURITY.md](SECURITY.md) — Vulnerability disclosure policy
- [GitHub Discussions](https://github.com/Asketisch/ZhuYe-CLI/discussions) — Questions and discussion
- [GitHub Issues](https://github.com/Asketisch/ZhuYe-CLI/issues) — Bug reports and feature requests

## Attribution / Third-Party Notices

This project builds on the following open-source works (full attribution in [NOTICE](NOTICE)):

- [ZhuYe](https://github.com/Asketisch/ZhuYe) — Core engine (Apache-2.0), consumed via git submodule
- [nornagon/ratatui](https://github.com/nornagon/ratatui) and [nornagon/crossterm](https://github.com/nornagon/crossterm) — Forks that expose unstable features (MIT)

---

**Note on language policy**: All source-code comments, commit messages, and PR descriptions in this repository **must be written in Chinese**. This applies to contributions — please see [CONTRIBUTING.md](CONTRIBUTING.md) before opening a PR. This README is provided in English only for accessibility of the project overview.