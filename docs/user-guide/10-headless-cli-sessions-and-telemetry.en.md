# Chapter 10: Headless CLI, Session Management & Telemetry

<p align="center">  <a href="10-headless-cli-sessions-and-telemetry.md">中文</a> · <b>English</b>  </p>

> Passing a subcommand to `zhuye-cli` executes it headlessly and exits without launching the TUI. This chapter covers all 6 top-level subcommands (18 sub-subcommands), session persistence and resume mechanics, and telemetry/OTLP/logging.

---

## 10.1 `session`: Local Session Management

Sessions persist under `~/.zhuye/sessions/YYYY/MM/DD/<session_id>.jsonl` (with rotated files `<id>.N.jsonl`), and human-readable names under `_names/<id>.name`. Both full UUIDs and unique prefixes are accepted.

| Command | Flags | Description |
|---|---|---|
| `zhuye-cli session ls` | `-n / --limit N` (20), `--model SUBSTR` | 6-column table (`session_id`, `model`, `started`, `msgs`, `tokens`, `cost`); subagent sessions prefixed with `↳` |
| `zhuye-cli session show <id>` | `<id>` | Metadata (`Parent:` for child sessions), token/cost totals, per-model breakdown, and first 5 message previews |
| `zhuye-cli session rm <id>` | `-y / --yes` | Delete session files (`--yes` skips confirmation) |
| `zhuye-cli session fork <id>` | `--branch NAME` | Fork complete history up to now into a new child session and print `--resume` instructions |
| `zhuye-cli session rename <id> "<name>"` | `<id>`, `<name>` | Save human-readable name atomically |
| `zhuye-cli session export <id>` | `-o / --out FILE` | Export session to Markdown (stdout if `--out` omitted; atomic write) |
| `zhuye-cli session stats` | `--workspace PATH` | Aggregate per-model calls and tokens across sessions |
| `zhuye-cli session search <query>` | `-n / --limit N` (50), `--json` | Case-insensitive full-text search across sessions |

---

## 10.2 `traces`: LLM Call & Span Diagnostics

Reads `zhuye-telemetry` logs from `~/.zhuye/traces/` (or `[telemetry].dir`):

| Command | Flags | Description |
|---|---|---|
| `zhuye-cli traces ls` | `-n / --limit N` (20) | List sessions with recorded model-io traces |
| `zhuye-cli traces show <id>` | `<id>` | Inspect per-call timestamp, latency, attempt, tokens, cost, request/response previews |
| `zhuye-cli traces spans [id]` | `[id]`, `-d / --days N` (7) | Inspect span logs including failed calls (`model.request.failed`) |

---

## 10.3 `preference`: Preference Approval Gate

```bash
zhuye-cli preference ls             # List pending / active / rejected preferences
zhuye-cli preference accept <key>   # Promote pending → active
zhuye-cli preference reject <key>   # Reject key permanently
zhuye-cli preference forget <key>   # Delete key
```

Uses cross-process file locking (`update_preferences`) to stay race-free with active sessions.

---

## 10.4 `discussion`, `workspace` & `security`

```bash
zhuye-cli discussion run --config discussion.toml [--output result.json]
zhuye-cli workspace clone <url> [--dest DIR] [--branch NAME] [--depth N]
zhuye-cli security audit [--workspace PATH]
```

---

## 10.5 Session Persistence & Resume Guarantees

- Resume with `-c` (latest), `-r <N>` (Nth latest), or `--resume <UUID-or-4+-char-prefix>`.
- Scans across all date buckets and merges rotated `.N.jsonl` files, continuing writes in the original file.
- Reuses `last_prompt_snapshot` when the model matches to preserve prompt-cache prefixes.
- Reports `unsettled_inputs` and `ToolExecutionUncertain` explicitly after crashes without ever replaying side effects automatically.

---

## 10.6 Telemetry, OTLP & Logs

- **Local Telemetry & Activity (`[telemetry]`)**: `enabled`, `dir`, `redact`, `max_bytes`, `record_tool_schemas`, `activity` (`~/.zhuye/activity/activity.jsonl`).
- **OTLP Analytics (`[analytics]`)**: `enabled`, `endpoint`, `service_name`, `flush_timeout_ms`, `headers`.
- **Langfuse (`[hooks.langfuse_tracker]`)**: `enabled`, `endpoint`, `public_key`, `secret_key`.
- **TUI Notifications (`[notifications.tui]`)**: `enabled`, `on_turn_complete`, `on_approval`, `on_error`, `channels` (`"bel"`, `"osc9"`, `"desktop"`).
- **Logs**: Written to `~/.zhuye/logs/tui-YYYY-MM-DD.log` (controlled via `RUST_LOG`, default `warn,zhuye=info`).
