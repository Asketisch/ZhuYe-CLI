# ZhuYe-CLI User Guide

<p align="center">  <a href="README.md">中文</a> · <b>English</b>  </p>

> Welcome to the complete user manual for **ZhuYe-CLI**. This guide covers every feature, workflow, TUI interaction, slash command, headless CLI subcommand, model routing and quota scheduling, built-in tools and OS sandboxing, plugin / MCP / LSP integration, configuration reference, and troubleshooting details.

## Scope & Design

ZhuYe-CLI is a terminal interactive client for AI agent workflows, built with a **TUI Presentation Layer + Core Engine (`zhuye-agent` submodule)** architecture:

- **Interactive TUI (Default Entry)**: Running `zhuye-cli` without a subcommand launches the terminal UI (powered by `ratatui` + `crossterm`). By default it uses an Inline Viewport to preserve native terminal scrollback, and also supports an alternate-screen fullscreen mode (`--fullscreen`).
- **Headless CLI (Subcommands)**: Passing `session`, `traces`, `preference`, `discussion`, `workspace`, or `security` executes the task headlessly and exits immediately without launching the TUI.
- **Built-in Engine Capabilities**: File operations, OS-sandboxed shell execution, Plan Mode, Goal Mode, multi-agent and subagent orchestration, externalized model-matched prompt library, cross-session memory, progressive Skills, Model Routing v2, Smart Switch wallet quota polling, and MCP / LSP clients are all wired out of the box.

> **Accuracy Note**: This manual is strictly grounded in the current codebase implementation. Placeholder commands (`placeholder`), unrecognized commands (`unrecognized`), and opt-in features are honestly marked with exact runtime behavior and available workarounds.

---

## Table of Contents

| Chapter | Document | Topics Covered |
|---|---|---|
| Ch. 1 | [Installation, Build & Quick Start](01-installation-and-quickstart.en.md) | Prerequisites, building & installing from source, initial model configuration, startup CLI flags, first-screen anatomy |
| Ch. 2 | [TUI Workspace, Composer & Keyboard Shortcuts](02-tui-workspace-and-keyboard.en.md) | Inline vs fullscreen viewports, 2-line HUD statusline, multi-line input, large paste, `@`/`$` completion, Vim mode, external editor, overlays, mouse, themes & accessibility |
| Ch. 3 | [Complete Slash Commands Reference](03-slash-commands.en.md) | Command popup, dual dispatch channels, all wired & panel commands in detail, placeholder/unrecognized lists with alternatives, custom slash commands |
| Ch. 4 | [Models, Smart Routing, Quotas & Cache Optimization](04-models-routing-and-quotas.en.md) | `[[model_group]]`, dynamic free model discovery, multi-credential pools, `model-routing` v2 tiers, `smart-switch` wallet polling, compaction & cache warming |
| Ch. 5 | [Core Workflows, Built-in Tools & Background Scheduling](05-agent-workflows-and-tools.en.md) | All 28 core built-in tools, concurrency & result budgets, Plan Mode, Goal Mode, `/side` side-channel, `background-watch`, `/loop`, `cron` & Autopilot |
| Ch. 6 | [Multi-Agent Collaboration, Subagents & Discussion](06-multi-agent-and-orchestration.en.md) | Custom agents, `call_<role>` subagents (sync/async/continuation/lineage), dedicated child models, Coordinator worktree isolation, `discussion` orchestration |
| Ch. 7 | [Prompts, Memory, Skills & Personalization](07-prompts-memory-skills-and-persona.en.md) | `AGENTS.md` project instructions, 3-tier prompt library & `/prompt`, `persona.toml` & `preference` approval gate, Markdown/SQLite memory, progressive Skills |
| Ch. 8 | [Permissions, OS Sandbox, Hooks & Security](08-permissions-sandbox-hooks-and-security.en.md) | 3-layer tool governance, mode cycling & `[S]cope` narrowing, `permissions.toml` rules, macOS Seatbelt / Linux Landlock+seccomp, prompt guard & sanitizer, hooks & security audit |
| Ch. 9 | [Plugins, MCP & LSP Integration](09-plugins-mcp-and-lsp.en.md) | All 13 bundled/gated plugins, external plugins & marketplaces, MCP client (stdio/HTTP/SSE + OAuth + live sync), LSP diagnostics integration |
| Ch. 10 | [Headless CLI, Session Management & Telemetry](10-headless-cli-sessions-and-telemetry.en.md) | Full reference for `session`, `traces`, `preference`, `discussion`, `workspace`, `security`; JSONL persistence & cross-day resume; telemetry, OTLP & Langfuse |
| Ch. 11 | [Configuration Reference, Env Vars, Hot Reload & Troubleshooting](11-configuration-and-troubleshooting.en.md) | Complete annotated `config.toml`, hot-reload matrix, environment variables reference, data directory layout, troubleshooting FAQ |

---

## 30-Second Quick Cheat Sheet

```bash
# 1. Clone recursively and build
git clone --recursive https://github.com/Asketisch/ZhuYe-CLI.git
cd ZhuYe-CLI
make build

# 2. Configure an API key (or try offline mock mode)
export ANTHROPIC_API_KEY="sk-ant-..."
# Or offline zero-network mode:
# export ZHUYE_MODEL=mock/mock-1

# 3. Launch interactive TUI
./target/release/zhuye-cli

# 4. Common launch flags
zhuye-cli --cwd /path/to/project        # Set working directory
zhuye-cli -c                            # Continue the most recent session
zhuye-cli --plan-mode                   # Start in read-only Plan Mode
zhuye-cli --full-auto                   # Full-auto Bubble mode (non-high-risk auto-approved)
zhuye-cli --fullscreen                  # Fullscreen alternate-screen mode

# 5. Common headless commands
zhuye-cli session ls                    # List saved sessions
zhuye-cli session export <id> -o out.md # Export session to Markdown
zhuye-cli traces ls                     # List local LLM call traces
zhuye-cli preference ls                 # Review learned preferences awaiting approval
```

---

## Data Directory Overview

User-level persistent data is stored under `~/.zhuye/` by default (relocatable via `ZHUYE_HOME`), while workspace-specific files live under `<workspace>/.zhuye/`:

```text
~/.zhuye/
├── config.toml              # Main configuration (supports hot reload)
├── permissions.toml         # Persisted runtime permission rules (always-allow)
├── preferences.json         # Learned user preferences (pending / active / rejected)
├── persona.toml             # Global persona profile (workspace file takes precedence)
├── AGENTS.md                # Global project instructions (optional)
├── prompt_history.jsonl     # Input history (used by ↑/↓ and Ctrl+R)
├── theme                    # Persisted theme id (dark / light / no-color)
├── sessions/                # Session JSONL files and _names/<id>.name
├── traces/                  # model-io-*.jsonl and span-log/
├── activity/                # activity.jsonl audit log
├── logs/                    # tui-YYYY-MM-DD.log runtime logs
├── session-notes/           # Session notes JSONL
├── prompts/                 # User-level prompt overrides (*.md)
├── commands/                # User-level custom slash commands (*.md)
├── agents/                  # User-level main agent definitions (*.md)
├── subagents/               # User-level subagent definitions (*.md)
├── skills/                  # User-level skill packs (<name>/SKILL.md)
└── plugins/                 # Plugin cache and installed_plugins.json

<workspace>/.zhuye/
├── plan/                    # Plan Mode drafts (*.md)
├── prompts/                 # Workspace prompt layers (*.md)
├── commands/                # Workspace custom slash commands (*.md)
├── agents/                  # Workspace main agent definitions (*.md)
├── subagents/               # Workspace subagent definitions (*.md)
├── skills/                  # Workspace skill packs (<name>/SKILL.md)
├── permissions.toml         # Workspace permission rules (higher priority than user-level)
├── persona.toml             # Workspace persona profile (higher priority than user-level)
└── spill/                   # Oversized tool output spill files (read back via byte pagination)
```
