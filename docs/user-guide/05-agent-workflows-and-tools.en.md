# Chapter 5: Core Workflows, Built-in Tools & Background Scheduling

<p align="center">  <a href="05-agent-workflows-and-tools.md">中文</a> · <b>English</b>  </p>

> This chapter documents all built-in tools and execution semantics, along with ZhuYe-CLI's major workflows: **Plan Mode**, **Goal Mode**, **Side-Channel (`/side` / `/btw`)**, **Background Watch**, and **Scheduled / Queued Execution (`/loop`, `cron`, `goal-queue`, `autopilot`)**.

---

## 5.1 Built-in Tools & Execution Model

ZhuYe-CLI registers **25 unconditional core built-in tools + 3 gated plugin tools**, plus runtime integration tools (Memory, Preference, Notes, Skills, Cron, Task/Team, MCP, LSP):

### Core Tool Catalog

| Category | Tools | Capabilities & Guards |
|---|---|---|
| **Files & Notebooks** | `read` | Line pagination (`offset`/`limit`, max 2000 lines) and UTF-8 safe byte pagination (`byte_offset`/`byte_limit`, max 4096 bytes/page); 32 MiB file limit |
| | `write` | Atomic file overwrite (temp+rename) returning unified diff; enforces `ReadBeforeEditHook` and requires approval when writing outside workspace |
| | `edit` | Exact `old_string` replacement with `mtime` drift check (read-before-edit enforced) |
| | `delete_file` | Deletes a single file (never directories) |
| | `notebook_edit` | Cell-level Jupyter `.ipynb` editing (gated by `notebook` plugin, enabled by default) |
| **Search & AST** | `glob` | Substring path search respecting `.gitignore`, sorted newest-first by mtime (limit 1000) |
| | `grep` | Regex search with optional `rank="bm25"` relevance sorting (default 100 matches) |
| | `ast` | Tree-sitter AST inspection |
| **Shell & Background** | `bash` | Workspace shell execution with persistent cwd (accepts `cmd`/`command`/`cmdline`); supports `run_in_background=true`; sandboxed; 100 KiB per-stream cap |
| | `background_status` | Inspects background tool execution state |
| | `background_wait` | Event-driven wait for background tasks (provided by `background-watch` plugin, enabled by default) |
| | `background_kill` | Terminates a background task (provided by `background-watch` plugin) |
| **Web** | `web_fetch` | Fetches URLs to Markdown with SSRF protection (5 MiB body / 50,000 char cap) |
| | `web_search` | Brave Search API (`web-search` plugin, enabled by default; requires `[web_search].api_key` or `BRAVE_API_KEY`) |
| **User Interaction & Media** | `ask_user` | Inline free-text prompt (supports `secret=true` redaction; `Esc` cancels) |
| | `ask_user_question` | Structured 1–4 questions × 2–4 options modal (`↑`/`↓`, `Space`/`1`-`9`, `Enter`, `Esc`) |
| | `request_human_input` | Persistent cross-process human input polling |
| | `image_view` | Loads local images as multimodal content blocks |
| | `brief` | Summarizes attachments or long context blocks |
| **Context & Meta** | `tool_search` | Keyword search across registered tools |
| | `get_context_remaining` | Reports token usage, context window, and remaining budget |
| | `memory`, `preference`, `add_session_note` | Cross-session memory, preference observation, and session notes (see Ch. 7) |
| | `load_skill`, `read_skill_resource` | Progressive skill activation and resource loading (see Ch. 7) |
| **Git & Snapshots** | `EnterWorktree`, `ExitWorktree` | Enter/exit an isolated temporary git worktree |
| | `checkpoint`, `rewind` | Git snapshot tags (`zhuye-cp/<sha8>`) with automatic pre-rewind safety snapshots |
| **Planning & Scheduling** | `EnterPlanMode`, `ExitPlanMode`, `PlanWrite` | Read-only planning controls |
| | `cron` | Create and manage 5-field session cron jobs |
| | `deferred_call` | Dispatches deferred MCP tools when `tool-defer` plugin is enabled (off by default) |

### Concurrency & Tool Result Budget (`[tool_results]`)

- **Concurrency Barrier**: Consecutive read-only / concurrency-safe tools execute in parallel, while mutating tools (`bash`, `write`, `edit`) act as exclusive barriers while preserving submission order.
- **Spillover Budget**: Tool outputs entering model context are capped at 12 KiB by default (configurable via `[tool_results]`). Larger outputs spill to `<workspace>/.zhuye/spill/` with a preview and path so the model can page through them using `read(byte_offset=..., byte_limit=...)`. Set `persist = false` to truncate the middle without writing spill files.

---

## 5.2 Plan Mode

Plan Mode forces the agent to research read-only and draft a structured plan before modifying code:

1. **Enter Plan Mode**:
   - Launch with `--plan-mode`, cycle with `Shift+Tab`, run `/mode plan`, or run `/plan <task>`.
   - If the agent invokes `EnterPlanMode` autonomously, a confirmation modal appears (`1` to accept, `3` / `Esc` to cancel).
2. **Read-Only Research & Plan Draft**:
   - HUD shows `[plan]`; `PlanModeGate` blocks write tools, allowing only read/search tools plus `PlanWrite` and `ExitPlanMode`.
   - `PlanWrite` persists drafts to `<workspace>/.zhuye/plan/<name>.md` and updates the Plan section in `/tasks`.
3. **Approval & Execution**:
   - `ExitPlanMode` (or `/exit-plan`) opens the inline approval bar:
     - `1` (**Auto**): Approve plan and exit Plan Mode to execute automatically.
     - `2` (**Manual**): Approve plan and proceed with manual approvals.
     - `3` / `Esc` (**Revise**): Reject and keep revising inside Plan Mode.

---

## 5.3 Goal Mode

Run self-verifying multi-turn goals until acceptance criteria pass:

```text
/goal Migrate auth module and fix all unit tests --verify cargo test -p auth --budget 120000
```

- **Per-Turn Verification**: An independent verifier evaluates completion after every turn.
- **Verify + Budget Guards**: When `--verify <cmd>` is provided, both the command exit code `0` and an LLM `Met` verdict are required.
- **3-Strike Protection**: Automatically stops if blocked for 3 consecutive turns (`BLOCKED_THRESHOLD = 3`) or if `--budget` is exhausted.
- **Inspect / Clear**: Run `/goal` (no args) for a status snapshot, or `/goal clear` to exit Goal Mode.

Optional config defaults in `~/.zhuye/config.toml`:

```toml
[goal]
max_turns = 20
verification_model = "openai/gpt-4o"
verify_timeout_seconds = 120
```

---

## 5.4 Side-Channel (`/side` / `/btw`)

Ask an ad-hoc question without polluting the main conversation context or rollout:

```text
/side Briefly explain how apply_event handles streaming chunks in src/adapter.rs
# Or:
/btw What are the Rust 2024 let-else rules?
```

- Executes in an isolated branch thread with `recorder = None` (never writes to main rollout JSONL).
- Inherits parent permission mode, OS sandbox, and `InheritedPlanGate` (under `[tool_journal].strict = true`, mutating tools are denied in side channels).

---

## 5.5 Background Watch

Provided by the default-enabled `background-watch` plugin for `bash(..., run_in_background=true)`:

- **Zero-Polling**: Injects an anti-polling hook and registers `background_wait` and `background_kill`.
- **Auto-Wake When Idle**: When a background command finishes or fails while the main turn is idle, a notice (`将自动唤醒`) appears and automatically triggers a follow-up turn with the command's exit code and output.
- **Controls**: Inspect via `/ps` or `/tasks` (`Background` section); terminate via `/stop` (`/clean`) or `/stop <task_id>`.

Configure under `[plugins.config.background-watch]`:

```toml
[plugins.config.background-watch]
auto_wake_on_finish = true
include_failed = true
default_wait_timeout_ms = 120000
kill_tool_enabled = true
```

---

## 5.6 Scheduled & Queued Execution

- **`/loop <secs> <cmd>`**: Local TUI interval scheduler (`/loop 30 /status`, `/loop stop`). Submit `/loop stop` when the HUD spinner is idle.
- **Built-in `cron` Tool**: Supports 5-field cron expressions (`min hour dom month dow`). Polls every 30s by default (`ZHUYE_CRON_TICK_SECS`, `1..3600`).
- **`goal-queue` Plugin** (disabled by default; enable `"goal-queue@inline"`): Registers `goal` and `queue` tools with a persistent FIFO turn queue in `~/.zhuye/queue/<session>.json`.
- **Autopilot (`~/.zhuye/autopilot/config.json`)**: Persistent cron-driven turn/side-channel execution (`ZHUYE_AUTOPILOT_TICK_SECS`, default 30s), storing up to 100 runs in `history.json`.

---

## 5.7 Serial Turns, Strict Journaling & Crash Recovery

- **`[turn_scheduling] serial = true`**: Queues user inputs strictly in arrival order instead of running concurrent turns.
- **`[tool_journal] strict = true`**: Requires non-read-only tools to record start entries to the session journal before executing.
- **Stream & Crash Recovery**: Resumes interrupted streams from safe anchors (`StreamRecovery*`), and on `--resume` after a crash reports `unsettled_inputs` and `ToolExecutionUncertain` explicitly without ever silently replaying side effects.
