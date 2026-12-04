# Chapter 6: Multi-Agent Collaboration, Subagents & Discussion

<p align="center">  <a href="06-multi-agent-and-orchestration.md">中文</a> · <b>English</b>  </p>

> This chapter covers custom main agents, subagents (`call_<role>` sync/async dispatch, session continuation, dedicated child models, and session lineage), Coordinator mode with git worktree isolation, and multi-agent discussion orchestration via `zhuye-cli discussion run`.

---

## 6.1 Custom Main Agents (`.zhuye/agents/*.md`)

Customize the main agent's role, tools, and system prompt via Markdown files in:
- **Workspace**: `<workspace>/.zhuye/agents/<name>.md`
- **User global**: `~/.zhuye/agents/<name>.md`

If `default.md` exists, its body overrides the built-in prompt (`SystemPromptSource::Custom`); otherwise the externalized prompt library resolves `system.main` for the active model.

You can also trim tool visibility globally in `config.toml`:

```toml
[active]
tools = []                          # Non-empty acts as an allowlist intersection
disallowed_tools = ["web_fetch"]    # Merged as a union blocklist
```

---

## 6.2 Subagents (`call_<role>`)

Subagents delegate isolated tasks to child sessions without bloating the main context window. Up to **16 in-flight subagents** are supported concurrently per session.

### Precedence & Definition

Each subagent spec registers a `call_<role>` tool added to the always-on visible set. Resolution precedence:

1. `[[subagents]]` entries in `config.toml`
2. `<workspace>/.zhuye/subagents/*.md`
3. `~/.zhuye/subagents/*.md`
4. **Built-in fallback `explorer`** (only when all three above are empty; allowed tools: `bash`, `read`, `grep`, `glob`)

```toml
[[subagents]]
name = "Code Reviewer"
role = "reviewer"                   # Registers tool: call_reviewer
model = "anthropic/claude-sonnet-4" # Optional; inherits parent model if omitted
system_prompt = ""                  # When empty, dynamically resolves subagent.reviewer per child model
allowed_tools = ["read", "grep", "glob"]
allowed_skills = ["code-review"]
max_turns = 12
```

### Sync, Async & Session Continuation

- **Sync (`mode="sync"`, default)**: Parent blocks until the subagent finishes and returns its result.
- **Async (`mode="async"`)**: Returns immediately so the parent can do other work, then suspends before ending the turn to inject async subagent results back into the same turn. Interrupting the parent cancels all in-flight children.
- **Continuation**: Pass a completed subagent's `session_id` and a new `prompt` to `call_<role>` to continue in that child's existing context and workspace (up to 64 retained sessions per parent factory).

### Dedicated Child Model Pool (`[subagent_models]`)

Route subagent calls to separate endpoints/models (hot-reloadable):

```toml
[subagent_models.openai]
api_key = "sk-..."
base_url = "https://api.openai.com/v1"
model = "gpt-4o-mini"
timeout_secs = 120

[subagent_models.ollama]
base_url = "http://127.0.0.1:11434"
model = "qwen3:8b"
```

### Session Lineage

Child subagent sessions persist to their own JSONL files with `parent_session_id` set and parent workspace inherited:
- `zhuye-cli session ls` prefixes child sessions with `↳`.
- `zhuye-cli session show <id>` displays `Parent: <parent_id>`.

### TUI Inspection

- `/tasks` (or `/agents`): Inspect `Agents` status (`○` idle, `◐` running, `●` done).
- `/subagents`: Print active subagents inline.
- `/split`: Side-by-side snapshot of the last **2 active subagents** (run `/split` again to refresh; `/split off` or `Esc` to close).

---

## 6.3 Coordinator Mode (`[coordinator]`)

Enables multi-worker task coordination with git worktree isolation:

```toml
[coordinator]
enabled = true
max_workers = 4
# system_prompt_path = "/path/to/coordinator_prompt.md"
```

- Injects `coordinator.system` (or `system_prompt_path`) into the prompt builder.
- Isolates workers in git worktrees (returns an explicit error if no git root is found or worktree creation fails).
- Reflected in `/status` as `coordinator=on`.

---

## 6.4 Multi-Agent Discussion (`zhuye-cli discussion run`)

Run structured multi-role discussions driven by a `discussion.toml` config:

```toml
[discussion]
mode = "concurrent"
topic = "Evaluate splitting the auth service into a standalone microservice"
consensus_window = 1
max_rounds = 10
mailbox_capacity = 64

[[agents]]
role = "architect"
system_prompt = "System architect focused on scalability and module boundaries."
allowed_tools = ["read", "grep", "glob"]

[[agents]]
role = "security"
system_prompt = "Security engineer focused on zero-trust, credentials, and threat surfaces."
allowed_tools = ["read", "grep"]
```

Run via CLI:

```bash
zhuye-cli discussion run --config discussion.toml
zhuye-cli discussion run -c discussion.toml -o result.json
```

When no LLM provider is configured, `discussion run` gracefully falls back to `run_noop` for offline/CI friendliness.
