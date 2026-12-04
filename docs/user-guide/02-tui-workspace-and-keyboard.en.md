# Chapter 2: TUI Workspace, Composer & Keyboard Shortcuts

<p align="center">  <a href="02-tui-workspace-and-keyboard.md">中文</a> · <b>English</b>  </p>

> This chapter covers ZhuYe-CLI's two terminal viewport modes, the 2-line HUD statusline, Composer capabilities (multi-line input, `@`/`$` completion, paste placeholders, history search, Vim mode, external editor), overlays & pagers, opt-in mouse support, and themes & accessibility.

---

## 2.1 Viewport Modes: Inline vs Fullscreen

ZhuYe-CLI supports two terminal rendering models:

| Aspect | Inline Viewport (Default) | Fullscreen (`--fullscreen` / `ZHUYE_CLI_FULLSCREEN=1`) |
|---|---|---|
| **Terminal Screen** | Stays on the main screen without entering alternate screen | Enters alternate screen (`ESC[?1049h`) on boot and restores main screen on exit (`ESC[?1049l`) |
| **Scrolling History** | Committed lines are flushed into the terminal's **native scrollback**; use your terminal's native scrollbar, trackpad, or wheel | History is rendered inside the full-screen buffer; scroll using `PageUp` / `PageDown` (10 lines per step) |
| **Window Resize** | Automatically clears and reflows `state.history` to match the new terminal width | Redraws cleanly to the new alternate-screen dimensions |
| **Best For** | Native terminal text selection, native search (`Cmd+F`), and native scrollbars | Keeping prior shell output untouched, or full-screen workflows inside `tmux`/SSH |

> **Tip**: In either mode, press `Ctrl+T` or type `/help` to open the full-screen Transcript pager, and press `Ctrl+L` to force a full redraw.

---

## 2.2 The 2-Line HUD Statusline

Located directly below the composer, the 2-line HUD shows real-time session telemetry:

### Line 1: Identity Line

Example:

```text
⠹ openai/gpt-4o → anthropic/claude-sonnet-4 · my-repo git:(main) · Context ████░░░░░░ 42% · $0.0124  [NORMAL]  [plan]  Ctrl+C to quit
```

| Segment | Meaning |
|---|---|
| `⠹` / `运行中` | Busy spinner; in screen-reader mode (`ZHUYE_SCREEN_READER=1`), replaced by static text |
| `model` / `model → hit_model` | Configured model; if Smart Switch, Model Routing, or fallback routed to a different model, displays `→ actual_model` in warning color (truncated to 24 chars) |
| `cwd git:(branch)` | Workspace directory basename and active Git branch (branch omitted outside Git repos) |
| `Context ████░░ 42%` | Context window bar: normal (`<70%`), warning (`≥70%`), danger (`≥85%`). Screen-reader mode renders `Context 42%` |
| `$0.0124` | Accumulated session cost estimate (USD) |
| `[y/n]` / `Enter plan? [1]yes/[3]no` | Indicator shown when an approval or plan-entry prompt is pending |
| `[NORMAL]` | Shown when Vim mode (`/vim`) is enabled |
| `[prompt]` / `[plan]` / `[bubble]` etc. | Current permission mode badge (omitted in default `Auto` mode) |
| `Ctrl+C to quit` | Exit hint (hidden while an approval prompt is active) |

### Line 2: Metrics Line

Displays per-tool call counts across the session (up to 8 distinct tools, e.g., `✓ Glob ×2 │ ✓ Bash ×1`), or `no tool calls yet`.

---

## 2.3 The Composer Editor

The bottom composer handles text input, completions, attachments, and history.

### Multi-line Editing & Large Pastes

- **Insert Newline**:
  - `Alt+Enter` (works across all terminals and PTYs).
  - `Shift+Enter` (requires Kitty keyboard protocol support in your terminal).
- **Large Paste Placeholders**:
  - Bracketed paste (`?2004h`) prevents pasted newlines from triggering submission.
  - Large pastes insert an atomic placeholder `[Pasted Content N chars]` (with `#2`, `#3` suffixes for repeated identical sizes) and expand cleanly upon submission without splitting multi-byte CJK/Emoji characters.
  - For very long or heavily structured prompts, press `Ctrl+G` to edit in `$VISUAL` / `$EDITOR`.

### `@` File Mentions & `$` Skill/Plugin Mentions

- **Typing `@`**: Triggers workspace file search completion (e.g., `@src/main.rs`). Embedded email addresses or path fragments are ignored.
- **Typing `$`**: Triggers skill/plugin mention completion (`$skill-name`), while avoiding common environment variable forms like `$HOME` or `{ZHUYE_HOME}`.
- **Pressing `Esc`**: Dismisses the completion popup and marks that token as dismissed until edited.

### Image Attachments

The composer supports attaching local image paths (submitted via `UserInputItem::LocalImage` to multimodal-capable models) as well as remote image URL lines (`[Image #N]`) above the textarea.

> **Note**: In the current TUI build, the `/image` (`/img`) command and image picker overlay are not wired. However, the agent can inspect local images on disk anytime via the built-in `image_view` tool.

### Input History & Incremental Search

- **Persistent Cross-Session History**: Prompts are saved to `~/.zhuye/prompt_history.jsonl` and persist across restarts.
- **`↑` / `↓`**: Navigate previous/next inputs (only triggers at the top/bottom boundary line in multi-line drafts so normal cursor movement works inside drafts).
- **`Ctrl+R` (Reverse Incremental Search)**:
  - Opens an incremental search bar in the footer and previews matches in the editor body.
  - Press `Ctrl+R` / `↑` for older matches, `Ctrl+S` / `↓` for newer matches.
  - Press `Enter` to accept the preview as an editable draft, or `Esc` / `Ctrl+C` to cancel and restore your exact pre-search draft.

### Line Editing & Kill Ring

- `Ctrl+A` / `Home`: Move to start of line.
- `Ctrl+E` / `End`: Move to end of line.
- `Ctrl+K`: Kill from cursor to end of line.
- `Ctrl+U`: Kill from start of line to cursor.
- `Ctrl+W` / `Alt+Backspace`: Delete word backward.
- `Ctrl+Y`: Yank killed text back into the composer (**the kill buffer persists across prompt submissions and slash dispatches**, so you can `Ctrl+K` a draft, run `/status`, and `Ctrl+Y` it back).

### Vim Editing Mode (`/vim`)

Toggle Vim modal editing with `/vim` (`[NORMAL]` appears in the HUD):

- Starts in `NORMAL` mode with standard motions and operators (`h`/`j`/`k`/`l`, `w`/`b`/`e`, `0`/`$`, `x`, etc.).
- At top/bottom boundaries, `j`/`k` navigate input history; inside multi-line drafts they move the cursor.
- Enter `INSERT` mode with `i`, `a`, `A`, `I`, `o`, `O`; press `Esc` to return to `NORMAL`.
- Run `/vim` again to disable and return to standard editing.

### External Editor (`Ctrl+G`)

Pressing `Ctrl+G` launches `$VISUAL` or `$EDITOR` with your current composer draft:

1. Cleanly suspends raw mode and alternate screen (including in `--fullscreen` mode).
2. Opens the draft in your editor.
3. Upon saving and exiting, restores the TUI and populates the composer with `External editor closed; content loaded into composer.`.

---

## 2.4 Global Keyboard Shortcuts

When no modal or overlay is active:

| Shortcut | Action | Notes |
|---|---|---|
| `Enter` | Submit message or slash command | **Note**: Submitting while a turn is busy is ignored and preserves your draft (see Ch. 11) |
| `Alt+Enter` / `Shift+Enter` | Insert newline | `Shift+Enter` requires Kitty keyboard protocol |
| `Tab` (when composer is empty) | Cycle permission mode (`Auto → Prompt → Plan → Auto`) | When non-empty, `Tab` remains available for completion/indentation |
| `Shift+Tab` | Always cycle permission mode (`Auto → Prompt → Plan → Auto`) | Works regardless of composer contents |
| `Ctrl+T` | Open **Transcript** overlay | Press `Esc` or `Ctrl+T` to close |
| `Ctrl+O` | Copy last agent reply to clipboard | Uses OSC 52 + clipboard backend |
| `Ctrl+G` | Edit current draft in external editor (`$VISUAL` / `$EDITOR`) | — |
| `Ctrl+L` | Force full screen redraw | Useful after external terminal output noise |
| `Ctrl+R` | Reverse incremental history search | `Enter` accepts, `Esc` restores draft |
| `Esc` (idle) | Dismiss popup or return to Vim `NORMAL` mode | — |
| `Esc` (busy) | Send turn interrupt (`Op::Interrupt`) | Debounced to prevent duplicate notices |
| `Ctrl+C` (idle) | Exit TUI immediately (exit code `0`) | If a picker is open, press `Ctrl+C` twice within 1.5s to quit |
| `Ctrl+C` (busy) | **1st press**: Interrupt current turn; **2nd press within 1.5s**: Force quit TUI | Prevents accidental session loss while guaranteeing an escape hatch |
| `Ctrl+D` | Exit TUI when composer is empty; otherwise passed to composer | — |
| `Ctrl+Shift+D` | **Known terminal limitation**: Most terminals send byte `0x04` identically to `Ctrl+D` (which triggers exit). Use `/diff` instead | — |

---

## 2.5 Overlays & Pagers

When an overlay is active, it owns keyboard focus. Press `Esc` or `Ctrl+T` to close (`Prompt Picker` uses `Esc` / `q` / `Ctrl+C`):

| Trigger | Overlay Title | Purpose |
|---|---|---|
| `Ctrl+T` or `/help` / `/?` | `Transcript (Esc / Ctrl+T to close)` | Full-screen scrollable session transcript (`/help` also renders command & shortcut docs) |
| `/diff` | `Diff (Esc / Ctrl+T to close · /diff)` | Aggregated syntax-highlighted Unified Diffs from all file-modifying tool calls in the session |
| `/tasks` or `/agents` | `Tasks & Agents (Esc / Ctrl+T to close · /tasks)` | Split pane (width ≥60 cols): left side shows Transcript, right side shows **Plan**, **Agents** (`○/◐/●`), and **Background** tasks |
| `/plugin` or `/plugins` | `Installed Plugins` | Lists plugins installed under `~/.zhuye/plugins/` with version, scope (`[user]`/`[local]`/`[managed]`), enabled status, and path |
| `/split` | `Subagent split view (SNAPSHOT ...)` | Side-by-side snapshot of the last **2 active subagents** (re-run `/split` to refresh; `/split off` or `Esc` to close) |
| `/prompt` | `提示词 · ↑/↓ 选择 · Enter 应用 · s 保存默认 · Esc 关闭` | Select between `ZhuYe 默认`, `智能选择 (auto)`, `跟随共享默认`, or any available prompt profile; press `s` to save default |

### Scrolling Keys Inside Pagers

- `↑` / `k`: Scroll up 1 line
- `↓` / `j`: Scroll down 1 line
- `PageUp`: Page up (10 lines)
- `PageDown` / `Space`: Page down (10 lines)
- `Home` / `End`: Jump to top / bottom
- `Esc` / `Ctrl+T`: Close overlay

---

## 2.6 Opt-In Mouse Support

Mouse capture is **disabled by default** so native terminal scrollback and text selection work normally in Inline mode.

Enable mouse capture with:

```bash
export ZHUYE_TUI_MOUSE=1
```

Supported mouse actions:
- **Scroll Wheel**: Scrolls inside overlays and in `--fullscreen` mode (`PageUp` / `PageDown`).
- **Left Click on Approval Bar**: Click `[Y]es`, `[N]o`, `[A]ll`, or `[S]cope` directly when an approval prompt is displayed.
- **Trade-off**: Enabling mouse capture in Inline mode delegates scroll wheel events to the application instead of native scrollback; use `Ctrl+T` or `--fullscreen` to scroll history.

---

## 2.7 Themes & Accessibility

### Color Themes & Precedence

Three semantic palettes are built in: `dark` (default), `light` (light-background friendly, avoids `DarkGray`), and `no-color` (strips all foreground/background colors).

Startup precedence (highest to lowest):

1. `NO_COLOR` env var (follows [no-color.org](https://no-color.org/) — any value, even empty, disables color)
2. `ZHUYE_CLI_THEME` env var (`dark` | `light` | `no-color`)
3. Persisted `~/.zhuye/theme` file
4. Default `dark` palette

> **Tip**: Set `ZHUYE_CLI_COLOR_PROBE=0` to skip terminal foreground/background color probing at startup on older terminals.

### Screen Reader Mode

Enable screen-reader-friendly rendering with:

```bash
export ZHUYE_SCREEN_READER=1
```

When active:
- Replaces animated braille spinners with static text.
- Replaces block progress bars (`█░░`) with plain text (`Context 42%`).
- Full CJK wide-character, ZWJ emoji, and mixed-URL line-wrapping guards are active by default.
