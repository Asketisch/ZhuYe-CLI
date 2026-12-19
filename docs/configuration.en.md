# Configuration Reference

<p align="center">  <a href="configuration.md">中文</a> · <b>English</b>  </p>

> The TUI's CLI flags, data directory, environment variables, and the
> commonly used config.toml sections. The complete field-level definition of
> config.toml is provided by the core engine — see the submodule's
> [zhuye-agent/docs/guides/configuration.en.md](../zhuye-agent/docs/guides/configuration.en.md).
> For commands and key bindings see [slash-commands.md](slash-commands.en.md);
> for architecture see [architecture.md](architecture.en.md).

## 1. Data Directory `~/.zhuye/`

User data is concentrated in `~/.zhuye/` (the engine-side `ZHUYE_HOME` can
relocate the whole directory):

| Path | Contents |
|------|------|
| `config.toml` | Main configuration (provider / permissions / sandbox / telemetry, etc.); hot-reloaded on change, no restart needed |
| `sessions/` | Session rollouts (JSONL); `_names/<id>.name` holds human-readable session names |
| `traces/` | LLM call records `model-io-sess_<session_id>.jsonl` (written by zhuye-telemetry) |
| `logs/` | TUI runtime logs `tui-<date>.log` (attach the relevant snippet when reporting issues; remember to redact) |
| `permissions.toml` | Runtime always-allow permission persistence |

Workspace-local files (not part of user data):

| Path | Contents |
|------|------|
| `<workspace>/.zhuye/plan/<name>.md` | Plan mode drafts (written by PlanWrite, read by ExitPlanMode) |
| `<workspace>/.zhuye/prompts/*.md` | Session prompt layers (listed / switched via `/prompt`; `/prompt reload` rescans after edits) |
| `<workspace>/.zhuye/commands/*.md` | Workspace-local custom slash commands (merged with `~/.zhuye/commands/*.md`) |
| `<workspace>/.zhuye/permissions.toml` | Workspace-level permission persistence store (takes precedence over user store) |

## 2. CLI Flags

Launching without a subcommand starts the TUI. Common flags (see
`zhuye-cli --help` for the full list):

```bash
zhuye-cli [--cwd PATH] [--prompt TEXT] [--agent NAME] [--prompt-profile NAME]
            [-i PATH]... [--plugin PATH]... [--disable-plugin ID]...
            [--plugin-profile standard|pure] [-c] [-r N] [--resume ID]
            [--plan-mode | --full-auto] [--fullscreen] [--auto-root]
            [--ephemeral-tasks] [--ephemeral-teams]

# Examples
zhuye-cli --prompt "refactor this module for me"            # launch with an initial prompt
zhuye-cli --agent reviewer --prompt "review current branch" # select an agent profile + prompt
zhuye-cli --prompt-profile concise                          # activate a prompt-profile layer
zhuye-cli -i ./diagram.png --prompt "analyze diagram"       # attach an image at launch
zhuye-cli --plugin ./my-plugin                              # load an extra local plugin directory
zhuye-cli --disable-plugin plan-mode                        # disable a bundled plugin by id (repeatable)
zhuye-cli --plugin-profile pure                             # pure preset (core essentials + whitelisted only; alias --profile)
zhuye-cli --resume sess_abc123                              # resume a specific session
zhuye-cli -c                                                # continue the last session
zhuye-cli -r 2                                              # resume the 2nd most recent session
zhuye-cli --plan-mode                                       # start in Plan mode
zhuye-cli --full-auto                                       # full-auto mode (Bubble, auto-approves non-critical ops; alias --yolo)
zhuye-cli --fullscreen                                      # alternate-screen fullscreen (also ZHUYE_CLI_FULLSCREEN=1)
zhuye-cli --cwd /path/to/project                            # set the working directory
```

With a subcommand (26 headless groups including `exec` / `serve` / `mcp-serve` / `eval` / `capabilities` / `session` / `traces` /
`plugin` / `task`, etc.) the binary runs headlessly and exits when done; see the "CLI Subcommands"
section of the README or `zhuye-cli <subcommand> --help`.

## 3. Environment Variables

| Variable | Purpose |
|------|------|
| `OPENAI_API_KEY` / `ANTHROPIC_API_KEY` | Env fallback credentials for the same-named model groups (`id = "openai"` / `"anthropic"`); pick one to get started (since v2 the fixed access sections are gone; other groups never read env) |
| `ZHUYE_MODEL` | Override the model spec; `=mock/mock-1` selects the built-in mock provider — offline, zero network |
| `ZHUYE_HOME` | Data directory, defaults to `~/.zhuye` |
| `ZHUYE_CLI_FULLSCREEN` | `=1` enables alternate-screen fullscreen mode (equivalent to `--fullscreen`) |
| `ZHUYE_SANDBOX_OS_LEVEL` | OS-level sandbox switch (macOS Seatbelt / Linux Landlock). Precedence: this variable > `[sandbox].os_level` > baseline; **on by default** — only an explicit `0` / `false` / `no` / `off` (or an empty value) disables it, any other value enables it |
| `ZHUYE_PLUGIN_REPO` | Override the standalone plugin Release repository (`owner/repo`), defaulting to `Asketisch/ZhuYe-Plugins` (used by bare-name `plugin install` and `plugin install-release`) |
| `ZHUYE_PLUGIN_API_BASE` | Override the GitHub API root for direct plugin installs (for offline tests / GitHub Enterprise; `plugin install-release` also accepts `--api-base`) |
| `ZHUYE_GITHUB_TOKEN` | Optional bearer token that raises the anonymous GitHub API quota; used for the release lookup behind bare-name plugin installs and for GitHub catalog requests from the plugin and skills marketplaces |
| `ZHUYE_MCP_ELICITATION_TTL_SECS` | Pending MCP elicitation timeout in seconds (default `300`, fail-closed `cancel` on expiry) |
| `RUST_LOG` | Log filtering, defaults to `warn,zhuye=info` |

## 4. Common config.toml Sections

Since v2 (upstream 8da90e5) the config surface is **model-group only**:
`[[model_group]]` is the single unit of model access. The v1 fixed sections
(`[anthropic]` / `[openai]` / `[ollama]`) no longer appear in written-back
configs — old configs are migrated automatically into equivalent model groups
on load, no manual edit required.

```toml
[active]
group = "openai"                    # active model-group id (falls back by
                                    # resolution order when absent:
                                    # env ZHUYE_PROVIDER → ZHUYE_MODEL mock
                                    # special-case → [active].group →
                                    # ZHUYE_MODEL prefix → first credentialed group)
# bundled_skills = true            # explicitly enable the bundled skill pack (off by default)

[[model_group]]                     # group id = model spec prefix (<id>/<model>)
id = "openai"                       # required, unique, no '/'; group id = registry pool name
endpoint = "openai"                 # wire format: openai | anthropic | ollama
api_key = ""                        # can stay empty for keyless endpoints
base_url = "https://api.kilo.ai/api/gateway"
model = "free"                      # "free" resolves to a real model at runtime
temperature = 0.3
max_tokens = 4096
timeout_secs = 300                  # HTTP timeout: connect + read-idle, two layers

[model]
context_window = 128000             # context ceiling (tokens); compaction thresholds follow
reasoning_effort = "high"           # thinking effort, clamped per model family before the wire

[routing]
max_attempts = 10                   # total attempt ceiling per model call (incl. auto retries)
```

Other commonly used sections (field-level definitions in the engine-side
document):

| Section | Purpose |
|------|------|
| `[permissions]` | Read-only permission rules (resolved as a chain with `permissions.toml`; MCP / plugin-sourced tools are forced to the `Prompt` floor) |
| `[sandbox]` | OS-level sandbox: `os_level` (unset = on by default, `false` disables explicitly; the `ZHUYE_SANDBOX_OS_LEVEL` env var wins), plus `writable_dirs` / `allow_network` / `protect_git`, etc. |
| `[sanitize]` | Persistence redaction (10 secret-pattern classes, extensible) |
| `[notifications.tui]` | Terminal notification toggles and channels |
| `[telemetry]` | `redact` / `max_bytes` / `record_tool_schemas`, etc. |
| `[model_discovery]` | Runtime resolution rules for `model = "free"` |
| `[plugins]` | `profile` (`standard` \| `pure`), `enabled_plugins` / `disabled_plugins` — bundled plugin preset and overrides (`plan-mode` / `goal-mode` / `smart-prompt` / `web-search`, etc. follow the profile gate; explicit disable keeps tools/surfaces unmounted; CLI `--plugin-profile` / `--disable-plugin` override per run) |
| `[subagent_models]` | Subagent-only model endpoints (v1 section name `[subagent_providers]`; the old name migrates on load) |

## 5. Further Reading

- [zhuye-agent/docs/guides/configuration.en.md](../zhuye-agent/docs/guides/configuration.en.md) —— complete config.toml field definitions (external link, submodule; includes the v1 → v2 migration table)
- [slash-commands.md](slash-commands.en.md) —— runtime adjustment entry points such as `/model` and `/permissions`
- [SECURITY.md](../SECURITY.en.md) —— the security perspective on the permission chain, sandbox, and redaction
