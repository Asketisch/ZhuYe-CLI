# Slash Commands and Key Bindings Reference

<p align="center">  <a href="slash-commands.md">中文</a> · <b>English</b>  </p>

> The runtime-outcome reference for every slash command inside the TUI, plus
> common key bindings. The outcome categories mirror the `MATRIX` in
> `tests/functional/test_slash.py` — that matrix is the single source of
> truth, and this document is its user-facing projection; both are updated
> together when commands are added or changed. For architectural background
> see [architecture.md](architecture.en.md); for configuration see
> [configuration.md](configuration.en.md).

## 1. Outcome Categories

Typing `/` opens the command list. Every command has a well-defined runtime
outcome in the current build:

| Category | Meaning |
|---|---|
| `wired` | Wired up with real behavior (switch models, enter goal mode, compact the context, etc.) |
| `panel` | Opens a panel / overlay (diff, tasks, transcript replay, pickers, etc.) |
| `placeholder` | The command is recognized but not wired into dispatch in this build; a placeholder notice is shown |
| `unrecognized` | The command is not recognized and the submission is silently swallowed (see the note below) |
| `exit` | Exits the TUI |

> `SLASH_REGISTRY` (`src/slash/registry.rs`) is the single source of truth:
> every command is parsed by `crate::slash::parse_slash` and exhaustively
> dispatched by `tui/slash_exec.rs::execute_slash`. `unrecognized` indicates
> feature/platform-gated or disabled commands in this build whose submission is
> ignored.

## 2. Wired Commands (43 groups)

| Command | Behavior |
|------|------|
| `/model [spec]` | Switch model and reasoning strength; without arguments, lists the provider's real model catalog |
| `/vim` | Toggle Vim input mode |
| `/status` | Current session configuration, routing, background-watch status, and token usage (per model) |
| `/usage` | Usage statistics |
| `/cost` | Cost statistics |
| `/effort <level>` | Set reasoning effort (`low`/`medium`/`high`/…) |
| `/compact [focus]` | Request context compaction to avoid hitting the context limit (optional focus instructions) |
| `/goal <text>` | Enter goal mode; without arguments, shows a goal-state snapshot |
| `/loop <secs> <cmd>` | Repeat a command at an interval (local scheduler; `/loop stop` cancels) |
| `/side [ls\|cancel <id>\|@<agent> <msg>\|<msg>]` | Start a side conversation, or list/cancel active side-channels |
| `/btw <message>` | Alias for the side conversation |
| `/agent [<name> [<prompt>]]` | List workspace/user agent profiles or spawn a side-channel agent |
| `/memories [project\|user\|session\|topics\|prefs]` | Inspect memory scopes, topics, and pending/active user preferences |
| `/hooks [ls\|enable\|disable <name>]` | Inspect live lifecycle hooks and toggle enablement (persisted to settings) |
| `/title [title\|reset]` | Show/set a custom terminal window title/session name, or reset to default |
| `/rewind` | Rewind to a historical user turn (passes exact `to_turn_id`; writes `.bak` rollout backup) |
| `/clear` | Clear the screen and confirm starting a new chat |
| `/delete` / `/rm-session` | Permanently delete the current session files (with confirmation) |
| `/archive` | Archive the current session |
| `/rename <name>` | Rename the current session |
| `/plan <goal>` | Initiate a Plan mode request (draft plan first, then approve and execute) |
| `/mode <mode>` | Switch working mode (`auto`/`plan`/`prompt`/`bubble`) |
| `/permissions` | Cycle or inspect permission modes |
| `/exit-plan` / `/exitplan` | Leave Plan mode (choose how to execute) |
| `/mention` / `/ref [path]` | Mention a file or switch reference mode |
| `/copy` | Copy the last reply as markdown |
| `/raw` | Toggle raw scrollback mode for copy-friendly terminal selection |
| `/init` | Create an `AGENTS.md` file in the workspace |
| `/review` | Review current changes |
| `/ide` | Toggle/inspect IDE context integration |
| `/lsp` | Language-server diagnostics status (document count / diagnostic count / server names) |
| `/todo` | Show the agent's current todo list |
| `/ps` | Show live background task queue |
| `/stop [id]` / `/clean` | Force-kill a specific or all background tasks |
| `/subagents` | Show sub-agents |
| `/personality` | View or toggle persona profile setting |
| `/retry` | Re-send the last user prompt |
| `/think` / `/thinking` | Toggle thinking-block visibility |
| `/version` | Show TUI version and Git SHA |
| `/doctor` | Run environment diagnostics |
| `/history` | Show recent user prompt history |
| `/files` | List git-tracked workspace files |
| `/branch` | List or create git branches |

## 3. Panel / Overlay Commands (18 groups)

| Command | Panel opened |
|------|------|
| `/diff` | git diff panel (including untracked files; Esc / Ctrl+T to close) |
| `/mcp` | MCP server status & curated-catalog overlay |
| `/plugin` / `/plugins` | Installed-plugins panel |
| `/skills [reload]` | Live `SkillsCatalog` + bundled skills panel (`/skills reload` rescans and sends `Op::RescanExtensions`) |
| `/fork [name]` | Fork from a historical user prompt (optional branch name argument) |
| `/new` | New-conversation overlay / starter |
| `/resume` | Resume saved session picker |
| `/help` / `?` | Available commands and shortcuts |
| `/tasks` / `/agents` | Tasks, background queue, and sub-agents panel |
| `/split` | Sub-agent split-view snapshot |
| `/prompt` | Session prompt-layer picker (lists available layers / the active layer) |
| `/debug-config` | Show redacted effective config and live runtime state (`popup_visible: false`, type manually) |
| `/keymap` | Keymap configuration panel |
| `/statusline` | Status-line item configuration picker |
| `/theme` | Syntax-highlighting theme picker |
| `/image` / `/img` | Image picker overlay |
| `/checkpoint` | Checkpoint snapshot picker |
| `/traces` | Recent LLM trace spans overlay |

## 4. Placeholder Commands (9 groups)

The following commands are recognized but not wired into dispatch in the
current build; submitting them shows a "not wired into dispatch in this
build" placeholder notice:

| Command | Intended purpose |
|------|------|
| `/experimental` | Experimental feature toggles |
| `/approve` | Approval settings |
| `/import` | Import setup and history from external agents |
| `/app` | Continue this session in the Desktop app |
| `/pets` / `/pet` | Terminal pet |
| `/logout` | Log out |
| `/feedback` | Send logs to maintainers |
| `/debug-m-drop` / `/debug-m-update` | Memory debugging |

## 5. Unrecognized / Gated Commands (5 groups)

The following commands are feature/platform-gated or not admitted in the
default build; submitting them has no effect:
`/setup-default-sandbox`, `/sandbox-add-read-dir`, `/apps`, `/rollout`, `/test-approval`.

## 6. Exit Commands

| Command | Behavior |
|------|------|
| `/exit` / `/quit` | Exit the TUI (process exit code 0) |

## 7. Common Key Bindings

The following key behaviors are locked by tests
(`tests/functional/test_keys.py`):

| Key | Behavior |
|------|------|
| `Enter` | Submit the current input |
| `Alt+Enter` | Newline (multi-line input) |
| `Shift+Tab` | Cycle permission modes |
| `Ctrl+O` | Copy the last reply |
| `Ctrl+G` | Edit the input in an external editor (fullscreen mode leaves / re-enters the alternate screen automatically) |
| `Ctrl+R` | Search input history |
| `↑` | Recall the previous input-history entry |
| `Ctrl+A` | Move the cursor to the start of the line |
| `Esc` | Close overlays / panels / pickers |
| `Ctrl+T` | Close panels (diff / transcript / tasks, etc.) |
| Large pastes | Chunked pasting stays coherent (bracketed-paste) |

With Vim mode enabled (`/vim`), Vim editing keys work in normal state.
