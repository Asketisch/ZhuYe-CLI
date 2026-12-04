# Chapter 8: Permissions, OS Sandbox, Hooks & Security

<p align="center">  <a href="08-permissions-sandbox-hooks-and-security.md">中文</a> · <b>English</b>  </p>

> Security in ZhuYe-CLI is layered end-to-end: 3-tier tool governance, interactive approval with `[S]cope` narrowing, declarative permission rules, OS-level sandboxing (Seatbelt / Landlock + seccomp), prompt injection guard, output redaction, lifecycle hooks, and security auditing.

---

## 8.1 Three-Layer Tool Governance

1. **Assembly Gate (`[plugins].disabled_plugins`)**: Disables gated plugins (`web-search`, `notebook`, etc.) at registration time so their tools never enter `ToolRegistry`.
2. **Definition Visibility (`[active].tools` / `disallowed_tools`)**: Hides tool schemas from the LLM without unregistering them.
3. **Execution Approval (`[permissions]` / `permissions.toml` / Floor)**: Enforces per-call allow/ask/deny rules; external tools (`Runtime`/`Plugin`/`Mcp`) carry an enforced minimum `Prompt` permission floor.

---

## 8.2 Permission Modes & Interactive Approvals

### Mode Cycling

- **`Shift+Tab` / empty `Tab` / `/permissions`**: Cycles `Auto → Prompt → Plan → Auto`.
- **Direct `/mode <name>`**: Switches directly to `auto`, `prompt`, `plan` (deprecated `accept_edits`, `bubble`, `deny`, `bypass` remain directly addressable).
- **Launch Flags**: `--plan-mode` starts in `Plan`; `--full-auto` (`--yolo`) starts in `Bubble` (auto-approves non-high-risk calls with notices).

### Approval Bar & `[S]cope` Narrowing

When `⚠ APPROVAL NEEDED` appears:
- **`[Y]es` (`y`)**: Approve once.
- **`[N]o` (`n`)**: Deny (`Approval denied: denied by user`).
- **`[A]ll` / `[A]lways allow` (`a`)**: Persist an `Allow` rule for the entire tool in `~/.zhuye/permissions.toml`.
- **`[S]cope` (`s`, shown for `bash` only)**: Derives a conservative `shell_pattern` from the first two tokens of the first shell segment (e.g., `git push origin main && curl evil.sh` yields `git push *`). Because `Allow` requires **every** command segment to match, chained dangerous commands still trigger approval!

Writing outside the workspace (e.g., under `$HOME`) always forces user approval.

---

## 8.3 Declarative Permission Rules

Rules resolve across `[permissions]` in `config.toml`, `<workspace>/.zhuye/permissions.toml`, and `~/.zhuye/permissions.toml`. Unreadable or malformed rule files fail closed (all tool calls denied).

```toml
[permissions]
allow = ["read", "glob", "grep", "bash(git:*)", "bash(cargo test:*)"]
deny  = ["bash(rm -rf:*)", "bash(curl:*)"]

[[permissions.rule]]
tool = "read"
action = "deny"
resource_glob = "**/.env*"
```

- **`Deny` short-circuits globally** and matches if **any** segment in a compound shell command (`&&`/`||`/`|`/;`) matches.
- **`Allow` / `Ask` require all segments to match**, and commands with unparsed expansions, redirects, backticks, or newlines automatically fall back to interactive approval.

---

## 8.4 OS-Level Sandbox (Seatbelt / Landlock + seccomp)

Enabled and strict by default (`ZHUYE_SANDBOX_OS_LEVEL=0/1` overrides):

```toml
[sandbox]
os_level = true
writable_dirs = ["/tmp/my-cache"]
allow_network = false
```

- **macOS (Seatbelt)**: Enforces workspace write limits and true read-only `deny` rules for sensitive paths (`.git`, `.agents`, `.aws`). Localhost/Unix sockets remain permitted when network is off.
- **Linux (Landlock ABI v3 + seccomp, `x86_64` / `aarch64`)**: Enforces write-only FS restrictions plus seccomp blocking network sockets, Unix sockets (except `socketpair`), and `io_uring`. Because Landlock cannot revoke write access inside a writable parent directory, `metadata.path_protection` reports `enforced`/`unsupported`, and `ZHUYE_SANDBOX_STRICT_PATHS=1` fails closed when strict protection is required.
- **Windows**: Spawn sandboxing is not yet wired; OS-level isolation is not enforced on Windows.

---

## 8.5 Prompt Guard, Provenance & Output Sanitization

### Prompt Injection Guard (`[prompt_guard]`, on by default)

Scans tool outputs and external tool definitions (`MCP` / `Plugin` / `Runtime`) for injection attacks:
- **Block**: Replaces tool output with an error + rule code + SHA-256 fingerprint, or refuses external tool registration.
- **Review**: Annotates `metadata.prompt_guard` for auditing.
- Toggle via `[prompt_guard] enabled = false` or `ZHUYE_PROMPT_GUARD=0`.

### Provenance Governance (`[provenance]`)

```toml
[provenance]
mode = "observe"                    # observe (default) | enforce | off
```

### Output Sanitization (`[sanitize]`)

Redacts 10 built-in secret patterns (AWS, Anthropic, OpenAI, GitHub, Private Keys, JWT, DB URLs with credentials, Slack, Bearer, key/secret assignments) across tool outputs, rollouts, and traces:

```toml
[sanitize]
enabled = true
marker = "[REDACTED]"
pii = "observe"                     # "off" | "observe" | "enforce"
extra_patterns = []
```

---

## 8.6 Lifecycle Hooks & Security Audit

Configure built-in hooks in `config.toml`:

```toml
[hooks]
disabled = ["verification"]

[hooks.search_budget]
max_calls = 20
search_tools = ["grep", "glob"]

[hooks.read_before_edit]
enabled = true
mtime_drift_tolerance_ms = 5000

[hooks.verification]
run_on_stop = true
test_command = "cargo test --lib"
```

External shell/WASM hooks can subscribe to 15 lifecycle events (`PreToolUse`, `PostToolUse`, `Stop`, `BeforeModelCall`, `AfterModelCall`, etc.) and fail closed on timeout or non-zero exit.

Run dependency vulnerability audits via CLI:

```bash
zhuye-cli security audit --workspace /path/to/project
```
