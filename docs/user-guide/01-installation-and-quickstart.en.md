# Chapter 1: Installation, Build & Quick Start

<p align="center">  <a href="01-installation-and-quickstart.md">中文</a> · <b>English</b>  </p>

> This chapter covers how to obtain ZhuYe-CLI, build and install it from source, complete a minimal model configuration, and understand the launch flags and first-screen layout.

---

## 1.1 System & Environment Requirements

- **Operating System**: macOS (full support, including Seatbelt sandbox), Linux (requires kernel Landlock ABI v3 + seccomp for OS sandboxing; `x86_64` / `aarch64` only), Windows (basic execution and ConPTY supported; OS-level spawn sandboxing is not yet wired).
- **Terminal**: Interactive TUI requires a real TTY. If `stdin` or `stdout` is piped or redirected, the binary exits immediately with `stdin/stdout is not a terminal (Device not configured)`.
- **Build Toolchain (when building from source)**:
  - Rust stable toolchain (`rust-toolchain.toml` pins `stable`, Edition 2024, MSRV `1.89`).
  - `git` (with submodule support for `zhuye-agent`).
  - Optional: `make`, `cargo-nextest`.

---

## 1.2 Installation & Building

### Option A: Pre-built Release Archives

Download the `.tar.gz` or `.zip` package for your platform from GitHub Releases, extract it, and place `zhuye-cli` somewhere in your `PATH` (such as `/usr/local/bin` or `~/.local/bin`).

### Option B: Build from Source

Always clone with `--recursive` so the core engine submodule `zhuye-agent` is checked out:

```bash
git clone --recursive https://github.com/Asketisch/ZhuYe-CLI.git
cd ZhuYe-CLI
```

If you already cloned without `--recursive`:

```bash
git submodule update --init --recursive
```

Choose a build target:

```bash
# 1. Standard Release build (thin LTO + stripped symbols)
make build
# Binary output: ./target/release/zhuye-cli

# 2. Fast Release build (no LTO, incremental compilation for local iteration)
./scripts/build.sh --fast
# Binary output: ./target/release-fast/zhuye-cli

# 3. Build and launch TUI immediately
make run

# 4. Install to PATH
make install                 # Installs to /usr/local/bin (may require sudo)
./scripts/install.sh --local # Installs to ~/.local/bin (no root needed)

# 5. Package distribution archive into dist/
make dist
```

### Cleaning Build Caches

To reclaim disk space accumulated by incremental compilation:

```bash
make gc       # Remove incremental caches across all profiles
make gc-deep  # Deep clean: also removes deps/.fingerprint/examples
```

---

## 1.3 Configuring Your First Model

Before starting, ZhuYe-CLI must resolve **at least one valid model group** and a **model name**; otherwise it fails fast and prompts you to configure `[[model_group]]`. Choose one of the three quick-start options below:

### Option A: Environment Variables (Anthropic / OpenAI)

For official Anthropic or OpenAI endpoints, setting the corresponding API key environment variable is enough (the engine falls back to implicit `anthropic` / `openai` groups):

```bash
# Anthropic
export ANTHROPIC_API_KEY="sk-ant-..."

# Or OpenAI
export OPENAI_API_KEY="sk-..."

zhuye-cli
```

> **Note**: Since config schema v2, environment variable credential fallbacks only apply to group IDs `anthropic`, `openai`, `ollama`, and `google` (`ANTHROPIC_API_KEY`, `OPENAI_API_KEY`, `OLLAMA_HOST`/`OLLAMA_API_KEY`, `GEMINI_API_KEY`/`GOOGLE_API_KEY`). Custom group IDs never read environment variables and must set `api_key` in `config.toml`.

### Option B: Model Groups in `~/.zhuye/config.toml` (Recommended)

Create or edit `~/.zhuye/config.toml`:

```toml
[active]
group = "my-openai"

[[model_group]]
id = "my-openai"
label = "OpenAI Compatible Gateway"
endpoint = "openai"                         # openai | anthropic | ollama | google
base_url = "https://api.openai.com/v1"      # Replace with your gateway URL
api_key = "sk-..."                          # Leave "" for keyless local gateways
model = "gpt-4o"                            # Or "free" for dynamic free-model discovery
```

See [Chapter 4: Models, Smart Routing, Quotas & Cache Optimization](04-models-routing-and-quotas.en.md) for full details on multi-credential pools, Ollama parameters, and routing.

### Option C: Offline Zero-Network Mode (Built-in Mock Provider)

Try the TUI, shortcuts, and workflows without any API key or network access:

```bash
ZHUYE_MODEL=mock/mock-1 zhuye-cli
```

---

## 1.4 Launch Flags & CLI Options

Running `zhuye-cli` without a subcommand launches the interactive TUI:

```text
zhuye-cli [OPTIONS] [COMMAND]
```

### Global Flags (TUI & Headless Subcommands)

| Flag | Short | Description |
|---|---|---|
| `--cwd <PATH>` | `-C <PATH>` | Change working directory before dispatching (affects relative paths, workspace config lookup, and tool sandbox root) |
| `--help` | `-h` | Print help information |
| `--version` | `-V` | Print version information |

### TUI Launch Flags

| Flag | Short / Alias | Mutual Exclusion | Description |
|---|---|---|---|
| `--prompt <TEXT>` | — | — | Automatically submit this prompt as the first turn immediately after startup |
| `--continue-last` | `-c` | Conflicts with `-r` / `--resume` | Continue the most recent session, replaying history and appending to the original file |
| `--resume-by <N>` | `-r <N>` | Conflicts with `-c` / `--resume` | Resume the N-th most recent session (`1` = newest) |
| `--resume <ID>` | — | Conflicts with `-c` / `--resume` | Resume a session by full UUID or unique prefix of **at least 4 characters** |
| `--plan-mode` | — | Conflicts with `--full-auto` | Start directly in read-only **Plan Mode** (with `PlanModeGate` blocking writes) |
| `--full-auto` | `--yolo` | Conflicts with `--plan-mode` | Start in **Bubble full-auto mode**: non-high-risk tools auto-approve with notices; high-risk actions still prompt |
| `--fullscreen` | — | — | Start in terminal alternate-screen fullscreen mode (equivalent to `ZHUYE_CLI_FULLSCREEN=1`) |
| `--auto-root` | — | — | Walk upward from cwd to detect the project root (`.git`, `Cargo.toml`, or `.zhuye/`) as workspace |
| `--ephemeral-tasks` | — | — | Keep Task store in memory without persisting to disk |
| `--ephemeral-teams` | — | — | Keep Team store in memory without persisting to disk |

### Common Launch Examples

```bash
# Target a subdirectory, detect git root, and start a plan immediately
zhuye-cli -C ./packages/app --auto-root --plan-mode --prompt "Design an auth refactor plan"

# Resume a previous session by prefix in fullscreen mode
zhuye-cli --resume a1b2c3d4 --fullscreen

# Continue the last session in full-auto mode
zhuye-cli -c --full-auto
```

---

## 1.5 First-Screen Anatomy

When starting a fresh TUI session (non-resume), the screen consists of four vertical sections:

1. **Welcome Banner**:
   - Displays the dot-matrix pixel art logo, `ZhuYe` block header, version, and `/help for commands` hint.
   - **Smart Collapse on Resume**: When resuming a session (`-c` / `--resume` / `-r`) with prior messages, the large pixel logo is automatically omitted so restored messages remain visible inside the viewport.
2. **Conversation History & Live Area**:
   - User prompts are prefixed with `▶ `.
   - Assistant streaming and committed replies are prefixed with `• ` or `● `.
   - Tool execution results show `✓ <tool_name> (<N>ms)` or `✗ <tool_name> (<N>ms)` with argument/diff summaries.
   - System notices, snapshots, and warnings appear with markers like `⚠`, `🔄`, or `🗜`.
3. **Bottom Composer**:
   - Default placeholder: `Send a message… (shift+enter for newline)`.
   - In Plan Mode: `describe the task or /exit-plan to leave plan mode`.
   - Supports plain prompts, `/` slash command completion, `@` file mentions, and `$` skill/plugin mentions.
4. **Two-Line HUD Statusline**:
   - **Line 1 (Identity)**: Active model (`config_model → hit_model` if routed/fallback occurred), workspace dir and `git:(branch)`, `Context █░░ 6%` usage bar, accumulated cost, `[y/n]` / `[NORMAL]` / permission mode badges, and `Ctrl+C to quit`.
   - **Line 2 (Metrics)**: Per-tool call counters for the session (e.g., `✓ Glob ×2 │ ✓ Bash ×1`, or `no tool calls yet`).
   - **Responsive Height**: When terminal height `< 12` rows, Line 2 is hidden; when `< 8` rows, the entire HUD hides so the composer remains usable.

ZhuYe-CLI also updates the terminal tab title via `OSC 0` to `ZhuYe · <model> · [<mode>] · git:(<branch>)` so multiple terminal tabs stay distinguishable.
