# Chapter 7: Prompts, Memory, Skills & Personalization

<p align="center">  <a href="07-prompts-memory-skills-and-persona.md">中文</a> · <b>English</b>  </p>

> This chapter explains how to tailor your agent using `AGENTS.md` project instructions, the 3-tier model-matched prompt library, explicit `persona.toml` profiles, the `preference` approval gate, cross-session memory (Markdown & SQLite), session notes, and progressive Skills.

---

## 7.1 `AGENTS.md` Project Instructions

By default, `AgentsMdHook` reads `<workspace>/AGENTS.md` and `~/.zhuye/AGENTS.md` (if present) on the first turn and injects them as `## Project Instructions` so the agent follows your repo's conventions and test commands automatically.

Disable this behavior in `~/.zhuye/config.toml`:

```toml
[active]
agents_md = false                   # Default: enabled
```

---

## 7.2 Externalized Prompt Library & `/prompt`

System prompts, tool descriptions, and orchestration templates live outside the binary and resolve via a **3-tier fallback chain**:

```text
~/.zhuye/prompts/                   # User global layer
<workspace>/.zhuye/prompts/         # Workspace layer (overrides global)
├── default.md                      # Fallback layer
├── claude.md / gpt.md / gemini.md  # Vendor layers (11 built-in vendors)
├── deepseek.md / kimi.md / qwen.md
├── grok.md / glm.md / minimax.md / step.md / mimo.md
└── claude-sonnet-4-5.md            # Exact model layer
```

Override only the `## <key>` sections you want to customize:

```markdown
<!-- <workspace>/.zhuye/prompts/default.md -->
## system.main
You are a Rust systems engineer. Be concise and verify changes with commands.

## system.plan-mode
off                                 # Disable Plan Mode prompt section (off/none/disabled/false)

## runtime.active-mode
off
```

> **Note**: Empty sections are ignored by the parser; use the explicit keyword `off` (`none`, `disabled`, or `false`) to disable a mode section.

### Managing Prompts in TUI

- `/prompt`: Opens the interactive Prompt Picker (`ZhuYe 默认`, `智能选择`, `跟随共享默认`, and available profiles; press `s` to save default).
- `/prompt list`: Lists available layers and active selection.
- `/prompt reload`: Rescans `.zhuye/prompts/*.md` immediately without restarting.
- `/prompt use <profile>` / `/prompt default` / `/prompt auto` / `/prompt save <sel>`: Direct switching/persistence.

---

## 7.3 Persona Profiles & Preference Approval Gate

Two complementary personalization channels assemble into the core system prompt (before `## Plan Mode` and `## Agent Memory`):

### 1. Explicit Persona (`persona.toml`)

Create `<workspace>/.zhuye/persona.toml` (takes precedence) or `~/.zhuye/persona.toml`:

```toml
name = "ZhuYe"
voice = "Concise and direct; lead with conclusions and runnable commands."
principles = [
  "Never fabricate unverified file paths or command outputs.",
  "Follow repository conventions strictly.",
]
soul = "Familiar with Rust workspaces and submodule architecture."
```

Rendered as `## Persona` in the system prompt.

### 2. Learned User Preferences (`preference` Gate)

When the agent observes habits during conversation, it calls the `preference` tool (`observe`) to record them into `~/.zhuye/preferences.json` with status **`pending`**.

**Human Approval Gate (the model cannot self-approve)**:
- `pending` preferences are **never injected** into the system prompt.
- Only you can promote, reject, or delete preferences via the headless CLI:

```bash
zhuye-cli preference ls             # Inspect pending / active / rejected preferences
zhuye-cli preference accept <key>   # Promote pending → active (effective on next turn)
zhuye-cli preference reject <key>   # Permanently ignore this key
zhuye-cli preference forget <key>   # Delete a preference
```

If an active preference's value changes later, it automatically reverts to `pending` for re-approval.

### Global Toggle

```toml
[active]
persona = false                     # Disable both persona.toml and preferences.json injection
```

---

## 7.4 Cross-Session Memory & Session Notes

### Cross-Session Memory (`memory` tool + `CrossSessionRecallHook`)

Supports `project`, `user`, and `session` (in-memory) scopes across two selectable backends via `ZHUYE_MEMORY_BACKEND`:

| Backend | `ZHUYE_MEMORY_BACKEND` | Storage & Retrieval | Notes |
|---|---|---|---|
| **Markdown (Default)** | unset or `markdown` | `MEMORY.md` (`## <key>` sections) + BM25 ranking | Human-editable; supports periodic consolidation (`ZHUYE_MEMORY_CONSOLIDATE_SECS`, default `300`, `0` disables) and compact consolidation (`ZHUYE_MEMORY_CONSOLIDATION=session\|project\|user`) |
| **SQLite + FTS5** | `sqlite` | `memory.db` versioned store + FTS5 search | Auto-imports existing content idempotently; workspace-filtered cross-session recall; background file consolidation is disabled |

### Session Notes (`add_session_note`)

Up to 30 FIFO notes persisted in `~/.zhuye/session-notes/<thread_id>.jsonl`, injected every turn and preserved across `--resume` / `-c`.

---

## 7.5 Progressive Skills (`zhuye-skills`)

Skills (`<name>/SKILL.md`) load progressively in three stages so large manuals never bloat your baseline prompt:

1. **Discovery Directories** (precedence order):
   - `<workspace>/.zhuye/skills/` and `<workspace>/.agents/skills/`
   - `~/.zhuye/skills/` and `~/.agents/skills/`
   - Plugin-bundled `skills/`
   - Built-in coding skill pack (off by default; set `[active] bundled_skills = true` to enable)
2. **Activation**: Only names and descriptions appear initially (you can also reference them with `$skill-name` in the composer). The model calls `load_skill` and `read_skill_resource` on demand.
3. **Subagents**: Subagents inherit the parent `SkillsCatalog` filtered by `allowed_skills`.
