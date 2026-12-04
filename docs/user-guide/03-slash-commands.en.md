# Chapter 3: Complete Slash Commands Reference

<p align="center">  <a href="03-slash-commands.md">中文</a> · <b>English</b>  </p>

> This chapter documents every slash command in ZhuYe-CLI, including how the command popup works, the dual dispatch channels, detailed usage for every wired and panel command, honest tables of placeholder and unrecognized commands with alternatives, and custom user slash commands.

---

## 3.1 Command Popup & Input Rules

Typing `/` opens the interactive slash command completion popup:

- **Display Order**: Built-in commands are ordered by common usage frequency (not alphabetically), keeping `/model`, `/permissions`, `/vim`, etc. near the top.
- **Prefix Filtering**: Continuing to type (e.g., `/stat`) filters matching commands and descriptions.
- **Path Safety**: Plain text containing slashes (e.g., `/a/b`) is not intercepted as a command and is submitted normally to the agent.
- **Leading Space Quirk**:
  - Adding a leading space before an **unknown** command (e.g., `" /not-a-cmd"`) bypasses unknown-command blocking and submits it as plain text.
  - Adding a leading space before a **known legacy** command (e.g., `" /clear"`) still triggers the command because legacy dispatch calls `trim()`.

### Five Runtime Outcome Categories

Every slash command produces one of five deterministic outcomes in the current build:

1. **`wired`**: Fully hooked up with real behavior and UI feedback.
2. **`panel`**: Opens a full-screen or centered overlay panel.
3. **`exit`**: Exits the TUI cleanly (exit code `0`).
4. **`placeholder`**: Recognized by the popup, but not wired in the current TUI build; displays `⚠ /<cmd>: 此命令在当前构建中尚未接入分发`.
5. **`unrecognized`**: Filtered out by composer validation; the text remains in the input box with no notice.

---

## 3.2 Wired & Panel Commands in Detail

### Model & Reasoning Controls

#### `/model [spec]`
- **No arguments (`/model`)**: Queries the active model group's `/models` endpoint in the background, lists available models, and annotates `免费` / `免费?` according to `[model_discovery]` rules (providers without a catalog endpoint such as `mock` report an honest error).
- **With argument (`/model <spec>`)**: Switches the active model starting on the next turn.
  - Full spec (contains `/`), e.g., `/model anthropic/claude-sonnet-4`.
  - Short model name (no `/`), e.g., `/model gpt-4o` (prepends the active group ID automatically).
  - Validated against `ModelRegistry`; if unavailable, keeps the current model and notifies you.

#### `/effort <low|medium|high|xhigh|max|ultra>`
- Dynamically updates the reasoning effort for subsequent turns (`Op::SetEffort`).
- Clamped automatically before wire transmission per model family (`qwen` → `high`, `deepseek` → `max`, `OpenAI` → `ultra`).
- If `[routing.main.complexity]` or `[plugins.config.model-routing.complexity]` is configured, changing `/effort` also routes to the corresponding tier's model.

---

### Session Status, Usage & Context Management

#### `/status`
Prints a comprehensive session diagnostic snapshot:
- `model` (configured) and `hit model` (last actual model used)
- `cwd` and `git` branch
- `mode` (permission mode) and `vim` state
- `cost`, `tokens`, and `context window`
- `sandbox` status line
- `routing`: `model-routing=on/off · smart-switch=on/off · coordinator=on/off`
- `background`: `watch=on/off · active=<N>`
- `busy` state
- `per-model usage` (calls and input tokens per model)
- `context composition` (after at least one turn: `system_prompt`, `memory`, `skills`, `tool_schemas`, `mcp_tools`, `messages`)
- Prompt Injection Guard stats (`Op::QueryGuardStats`).

#### `/usage`
Shows the last turn's `input` tokens, `cached` tokens, and context `window` size.

#### `/cost`
Shows accumulated session cost estimate in USD.

#### `/compact [focus]`
Requests context compaction to avoid hitting the context window limit:
- `/compact`: Standard compaction escalation.
- `/compact focus on auth refactor`: Passes focus instructions (`Op::Compact { instructions }`) to preserve key details during summarization.

#### `/rewind`
Rewinds conversation history to a selected past user prompt:
- Opens a picker of previous user prompts.
- Confirming loads that prompt back into the composer and sends `Op::Rewind` (which writes a `.bak` backup of the rollout JSONL before truncating).
- **Tip**: To also revert workspace files on disk, ask the agent to invoke the built-in `rewind` tool (git checkpoint).

#### `/clear`
Clears the scrollback and visual conversation history after a two-step `[Y]es / [N]o` confirmation.

#### `/rm-session`
Permanently deletes the current session's JSONL files and `_names/<id>.name` upon `[Y]es` confirmation and exits.

#### `/exit` / `/quit`
Exits the TUI cleanly (exit code `0`).

---

### Workflows & Permission Modes

#### `/plan <task description>`
Enters read-only **Plan Mode** (`Op::EnterPlanMode`) with the specified task:
- `PlanModeGate` blocks write tools while the agent investigates and writes a structured plan to `<workspace>/.zhuye/plan/<name>.md` via `PlanWrite`.
- When ready, `ExitPlanMode` prompts you to approve execution.

#### `/exit-plan` (alias `/exitplan`)
Requests to leave Plan Mode and displays the approval bar:
- `[1] Auto`: Approve plan and execute automatically.
- `[2] Manual`: Approve plan and proceed with manual approvals.
- `[3] / [Esc] Revise`: Reject and remain in Plan Mode to revise.

#### `/mode [cycle|auto|prompt|plan|...]`
Inspects or sets the active permission mode (via legacy dispatch):
- `/mode` or `/mode cycle`: Cycles `Auto → Prompt → Plan → Auto`.
- `/mode auto` / `/mode prompt` / `/mode plan`: Switches directly to the specified mode.
- Deprecated modes (`accept_edits`, `bubble`, `deny`, `bypass`) can still be selected directly by name, though excluded from the UI cycle.

#### `/permissions`
Equivalent to `Shift+Tab`; cycles `Auto → Prompt → Plan → Auto`.

#### `/goal <objective> [--verify <cmd>] [--budget <tokens>]` / `/goal` / `/goal clear`
Controls self-verifying **Goal Mode**:
- `/goal <objective>`: Enters Goal Mode; an independent verifier evaluates goal completion at the end of each turn.
- `--verify <cmd>` (or `--verify=<cmd>`): Attaches a shell verification command (e.g., `--verify cargo test`) that must pass before completion.
- `--budget <tokens>`: Caps total tokens for the goal.
- `/goal` (no args): Shows a live snapshot (status, objective, turn count, tokens used, verify command, budget, consecutive blocked turns, and last verdict).
- `/goal clear`: Exits and clears Goal Mode.

#### `/loop <secs> <cmd>` / `/loop stop`
Local TUI scheduler (runs on the TUI event loop without extra background processes):
- `/loop 30 /status`: Runs `/status` every 30 seconds.
- `/loop 60 check build status`: Submits a prompt every 60 seconds (interval must be `>= 1` second).
- `/loop stop` or `/loop 0`: Cancels the active loop.
- **Note**: Because composer submissions are dropped while a turn is busy, submit `/loop stop` during an idle gap when the spinner is not active.

#### `/side <message>` (alias `/btw <message>`)
Starts an isolated **Side-Channel** conversation:
- Answers your question in an ephemeral branch thread **without polluting main context or writing to the main session rollout**.
- Inherits the parent session's permission mode, OS sandbox, and `InheritedPlanGate` (note: if `[tool_journal].strict = true`, non-read-only tools are rejected in side channels because side channels have no recorder).

---

### Background Tasks & Subagents

#### `/ps`
Lists active and recently completed background tasks with status glyphs, IDs, kinds, and elapsed milliseconds.

#### `/stop [task_id]` (alias `/clean`)
Stops running background tasks:
- `/stop` or `/clean`: Sends `Op::KillBackgroundTask` for all active background tasks.
- `/stop <task_id>`: Terminates only the specified task ID.

#### `/tasks` (alias `/agents`)
Opens the split-pane `Tasks & Agents` overlay showing Plan steps, Agents (`○/◐/●`), and Background tasks.

#### `/subagents`
Prints active subagents in the current session as a notice.

#### `/split [on|off]`
Opens or closes a side-by-side snapshot view of the last 2 active subagents (`/split` refreshes the snapshot; `/split off` or `Esc` closes it).

#### `/todo`
Displays the agent's current todo checklist written via `TodoWrite` (`✅` done, `🔄` in progress, `⬜` pending).

---

### Inspection, Prompts, Extensions & Editing

#### `/diff`
Opens the full-screen Diff overlay aggregating syntax-highlighted unified diffs from all file-modifying tool calls in the session.

#### `/help` (alias `/?`)
Opens the Transcript overlay with full command and shortcut documentation.

#### `/prompt [subcommand]`
Manages the externalized model-matched prompt library (`~/.zhuye/prompts/` and `<workspace>/.zhuye/prompts/`):
- `/prompt`: Opens the interactive Prompt Picker (`ZhuYe 默认`, `智能选择`, `跟随共享默认`, and available profiles; press `s` to save default).
- `/prompt list`: Lists available layers and active profile in chat history.
- `/prompt reload` (or `rescan`): Reloads `.md` prompt files from disk immediately without restarting.
- `/prompt default` / `/prompt auto` / `/prompt follow`: Switches selection strategy.
- `/prompt use <profile>` / `/prompt <layer>`: Pins a specific profile/layer.
- `/prompt save <default|auto|profile>`: Persists the selection.

#### `/mcp`
Scans `[mcp_servers.<name>]` in `~/.zhuye/config.toml` and prints configured MCP servers.

#### `/lsp`
Reports connected LSP servers, cached document count, and diagnostic count.

#### `/plugin` (alias `/plugins`)
Opens the `Installed Plugins` overlay listing installed plugins, versions, scopes, enabled flags, and paths.

#### `/vim`
Toggles Vim modal editing for the composer (`[NORMAL]` appears in the HUD when active).

#### `/ref`
Toggles reference search mode.

#### `/skills` and `/hooks`
Both commands are wired to explicit guidance notices in the current build:
- `/skills` directs you to `/debug-config`; skills are discovered automatically from `.zhuye/skills` and `.agents/skills` and activated by the model via `load_skill`.
- `/hooks` directs you to `[hooks]` in `~/.zhuye/config.toml`.

---

## 3.3 Placeholder & Unrecognized Commands

For complete transparency, here are the commands that are currently placeholders or unrecognized in this build, along with working alternatives:

### Placeholder Commands (30 commands — print `尚未接入分发`)

| Command | Working Alternative |
|---|---|
| `/rename <name>`, `/fork`, `/archive`, `/delete`, `/resume` | Use headless CLI: `zhuye-cli session rename / fork / rm`, or launch flags `--resume <id>`, `-c`, `-r N` |
| `/new` | Quit (`Ctrl+C`) and relaunch `zhuye-cli` |
| `/copy` | Press `Ctrl+O` to copy the last agent reply |
| `/review` | Ask the agent directly in plain text (e.g., "review my current git changes") |
| `/init` | Ask the agent to generate `AGENTS.md`, or run core `zhuye init` |
| `/theme` | Set `ZHUYE_CLI_THEME=dark\|light\|no-color` or `NO_COLOR=1` |
| `/memories` | Ask the agent to use the `memory` tool, or manage `MEMORY.md` / `ZHUYE_MEMORY_BACKEND=sqlite` |
| `/personality` | Edit `<workspace>/.zhuye/persona.toml` or `~/.zhuye/persona.toml` and use `zhuye-cli preference` |
| `/ide`, `/keymap`, `/experimental`, `/approve`, `/import`, `/agent`, `/raw`, `/mention`, `/debug-config`, `/title`, `/statusline`, `/pets` (`/pet`), `/app`, `/logout`, `/feedback`, `/debug-m-drop`, `/debug-m-update` | Use `@` for file mentions, keyboard shortcuts, or edit `~/.zhuye/config.toml` directly |

### Unrecognized Commands (17 commands — silently stay in composer)

These commands are hidden by feature gates or belong to dead legacy branches:
- Feature-gated: `/setup-default-sandbox`, `/sandbox-add-read-dir`, `/apps`, `/rollout`, `/test-approval`
- Unwired legacy paths: `/version`, `/doctor`, `/history`, `/files`, `/branch`, `/image` (`/img`), `/checkpoint`, `/traces`, `/think` (`/thinking`), `/retry`
  - Alternatives: `zhuye-cli --version`, `zhuye-cli traces ls/show/spans`, `↑`/`Ctrl+R` (history), `@` (files), `/effort` (reasoning effort), or ask the model to invoke `checkpoint` / `rewind` / `image_view`.

---

## 3.4 Custom User Slash Commands (No Plugin Needed)

Create reusable prompt shortcuts simply by dropping Markdown files into either directory:

- **Workspace-level**: `<workspace>/.zhuye/commands/<name>.md`
- **User-level**: `~/.zhuye/commands/<name>.md`

A file named `commands/review-pr.md` becomes `/review-pr [args]` inside the TUI (nested subdirectories are also supported).

### Template Format & Placeholders

```markdown
---
description: Review a file for security and performance issues
---
Please review $1 carefully for security and performance issues.
Additional instructions: $ARGUMENTS
```

- **Frontmatter `description`**: Shown in the `/` completion popup.
- **Placeholders**:
  - `$ARGUMENTS`: All text passed after the command name.
  - `$1` – `$9`: Positional whitespace-separated arguments.
- **Hot Reload**: Reloading `[plugins]` config rescans both user command directories and refreshes the command popup automatically.
