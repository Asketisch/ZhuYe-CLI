//! `zhuye-cli config` —— 查看 / 修改 / 列表 / 编辑 `~/.zhuye/config.toml`。

use anyhow::{Context, bail};
use zhuye_config::{ZhuyeConfig, default_config_path};

use super::login;

/// 打印生效配置文件（默认对凭据字段脱敏，`--reveal` 原样输出）。
pub fn show(reveal: bool) -> anyhow::Result<()> {
    let path = default_config_path().context("cannot locate config.toml")?;
    if !path.exists() {
        println!(
            "(no config file at {}; run `zhuye-cli login` or `zhuye-cli config set` to create one)",
            path.display()
        );
        return Ok(());
    }
    let raw = std::fs::read_to_string(&path).with_context(|| format!("read {}", path.display()))?;
    if reveal {
        print!("{raw}");
    } else {
        print!("{}", redact_toml(&raw));
    }
    Ok(())
}

/// 设置已知配置项并原子写盘。
pub fn set(key: &str, value: &str) -> anyhow::Result<()> {
    let mut cfg = login::load_for_update()?;
    if let Err(msg) = apply_set(&mut cfg, key, value) {
        bail!("{msg}");
    }
    let path = login::save_config(&cfg)?;
    println!("updated {key} in {}", path.display());
    Ok(())
}

/// 将指定配置项重置为默认/空值并写盘。
pub fn unset(key: &str) -> anyhow::Result<()> {
    let mut cfg = login::load_for_update()?;
    if let Err(msg) = apply_unset(&mut cfg, key) {
        bail!("{msg}");
    }
    let path = login::save_config(&cfg)?;
    println!("unset {key} in {}", path.display());
    Ok(())
}

/// 使用 `$VISUAL` / `$EDITOR` 打开 `config.toml`（回退 `vi`）。
pub fn edit() -> anyhow::Result<()> {
    let path = default_config_path().context("cannot locate config.toml")?;
    if !path.exists() {
        login::write_config_to(&ZhuyeConfig::default(), &path)?;
    }
    let editor = std::env::var("VISUAL")
        .or_else(|_| std::env::var("EDITOR"))
        .unwrap_or_else(|_| "vi".into());
    let status = std::process::Command::new(&editor)
        .arg(&path)
        .status()
        .with_context(|| format!("failed to spawn editor '{editor}'"))?;
    if !status.success() {
        bail!("editor '{editor}' exited with status {status}");
    }
    Ok(())
}

/// 列出全部已知配置键及其当前值（凭据脱敏）。
pub fn ls() -> anyhow::Result<()> {
    let cfg = zhuye_config::load_default();
    for key in allowed_keys() {
        println!("{:<28} = {}", key, current_value_of(&cfg, key));
    }
    Ok(())
}

/// 允许通过 `config set/unset/ls` 读写的白名单键名。
pub fn allowed_keys() -> &'static [&'static str] {
    &[
        "active.group",
        "active.credential",
        "active.max_iterations",
        "active.persona",
        "anthropic.api_key",
        "anthropic.base_url",
        "anthropic.model",
        "anthropic.timeout_secs",
        "openai.api_key",
        "openai.base_url",
        "openai.model",
        "openai.timeout_secs",
        "google.api_key",
        "google.base_url",
        "google.model",
        "google.timeout_secs",
        "ollama.api_key",
        "ollama.base_url",
        "ollama.model",
        "ollama.keep_alive_secs",
        "ollama.num_ctx",
        "ollama.num_gpu",
        "ollama.timeout_secs",
        "compact.trigger_tokens",
        "compact.trigger_ratio",
        "model.context_window",
        "model.reasoning_effort",
        "hooks.enabled",
        "plugins.profile",
        "prompt_guard.enabled",
    ]
}

fn group_mut<'a>(cfg: &'a mut ZhuyeConfig, id: &str) -> &'a mut zhuye_config::ModelGroupSection {
    if let Some(pos) = cfg.model_group.iter().position(|g| g.id == id) {
        return &mut cfg.model_group[pos];
    }
    cfg.model_group.push(zhuye_config::ModelGroupSection {
        id: id.to_string(),
        endpoint: id.to_string(),
        ..Default::default()
    });
    let idx = cfg.model_group.len() - 1;
    &mut cfg.model_group[idx]
}

fn group_opt(cfg: &ZhuyeConfig, id: &str) -> zhuye_config::ModelGroupSection {
    cfg.model_group
        .iter()
        .find(|g| g.id == id)
        .cloned()
        .unwrap_or_default()
}

/// 将 `key = value` 写入内存 `ZhuyeConfig`。
pub fn apply_set(cfg: &mut ZhuyeConfig, key: &str, value: &str) -> Result<(), String> {
    match key {
        "active.group" => cfg.active.group = Some(value.to_string()),
        "active.credential" => cfg.active.credential = Some(value.to_string()),
        "active.max_iterations" => cfg.active.max_iterations = Some(parse_u32(value, key)?),
        "active.persona" => cfg.active.persona = Some(parse_bool(value, key)?),
        "anthropic.api_key" => group_mut(cfg, "anthropic").api_key = Some(value.to_string()),
        "anthropic.base_url" => group_mut(cfg, "anthropic").base_url = Some(value.to_string()),
        "anthropic.model" => group_mut(cfg, "anthropic").model = Some(value.to_string()),
        "anthropic.timeout_secs" => {
            group_mut(cfg, "anthropic").timeout_secs = Some(parse_u64(value, key)?);
        }
        "openai.api_key" => group_mut(cfg, "openai").api_key = Some(value.to_string()),
        "openai.base_url" => group_mut(cfg, "openai").base_url = Some(value.to_string()),
        "openai.model" => group_mut(cfg, "openai").model = Some(value.to_string()),
        "openai.timeout_secs" => {
            group_mut(cfg, "openai").timeout_secs = Some(parse_u64(value, key)?);
        }
        "google.api_key" => group_mut(cfg, "google").api_key = Some(value.to_string()),
        "google.base_url" => group_mut(cfg, "google").base_url = Some(value.to_string()),
        "google.model" => group_mut(cfg, "google").model = Some(value.to_string()),
        "google.timeout_secs" => {
            group_mut(cfg, "google").timeout_secs = Some(parse_u64(value, key)?);
        }
        "ollama.api_key" => group_mut(cfg, "ollama").api_key = Some(value.to_string()),
        "ollama.base_url" => group_mut(cfg, "ollama").base_url = Some(value.to_string()),
        "ollama.model" => group_mut(cfg, "ollama").model = Some(value.to_string()),
        "ollama.keep_alive_secs" => {
            group_mut(cfg, "ollama").keep_alive_secs = Some(parse_i64(value, key)?);
        }
        "ollama.num_ctx" => group_mut(cfg, "ollama").num_ctx = Some(parse_u32(value, key)?),
        "ollama.num_gpu" => group_mut(cfg, "ollama").num_gpu = Some(parse_u32(value, key)?),
        "ollama.timeout_secs" => {
            group_mut(cfg, "ollama").timeout_secs = Some(parse_u64(value, key)?);
        }
        "compact.trigger_tokens" => cfg.compact.trigger_tokens = Some(parse_u32(value, key)?),
        "compact.trigger_ratio" => {
            let ratio = value
                .trim()
                .parse::<f32>()
                .map_err(|_| format!("invalid value '{value}' for {key} (expected f32)"))?;
            cfg.compact.trigger_ratio = Some(ratio);
        }
        "model.context_window" => {
            let sec = cfg.model.get_or_insert_with(Default::default);
            sec.context_window = Some(parse_u32(value, key)?);
        }
        "model.reasoning_effort" => {
            let sec = cfg.model.get_or_insert_with(Default::default);
            sec.reasoning_effort = Some(value.to_string());
        }
        "hooks.enabled" => {
            let items: Vec<String> = value
                .split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
            cfg.hooks.enabled = Some(items);
        }
        "plugins.profile" => {
            cfg.plugins.profile = value
                .parse::<zhuye_protocol::PluginProfile>()
                .map_err(|e| format!("invalid plugin profile '{value}': {e}"))?;
        }
        "prompt_guard.enabled" => {
            let sec = cfg.prompt_guard.get_or_insert_with(Default::default);
            sec.enabled = Some(parse_bool(value, key)?);
        }
        _ => return Err(format!("unknown key '{key}'; run `zhuye-cli config ls`")),
    }
    Ok(())
}

/// 重置已知配置项为 `None`。
pub fn apply_unset(cfg: &mut ZhuyeConfig, key: &str) -> Result<(), String> {
    match key {
        "active.group" => cfg.active.group = None,
        "active.credential" => cfg.active.credential = None,
        "active.max_iterations" => cfg.active.max_iterations = None,
        "active.persona" => cfg.active.persona = None,
        "anthropic.api_key" => group_mut(cfg, "anthropic").api_key = None,
        "anthropic.base_url" => group_mut(cfg, "anthropic").base_url = None,
        "anthropic.model" => group_mut(cfg, "anthropic").model = None,
        "anthropic.timeout_secs" => group_mut(cfg, "anthropic").timeout_secs = None,
        "openai.api_key" => group_mut(cfg, "openai").api_key = None,
        "openai.base_url" => group_mut(cfg, "openai").base_url = None,
        "openai.model" => group_mut(cfg, "openai").model = None,
        "openai.timeout_secs" => group_mut(cfg, "openai").timeout_secs = None,
        "google.api_key" => group_mut(cfg, "google").api_key = None,
        "google.base_url" => group_mut(cfg, "google").base_url = None,
        "google.model" => group_mut(cfg, "google").model = None,
        "google.timeout_secs" => group_mut(cfg, "google").timeout_secs = None,
        "ollama.api_key" => group_mut(cfg, "ollama").api_key = None,
        "ollama.base_url" => group_mut(cfg, "ollama").base_url = None,
        "ollama.model" => group_mut(cfg, "ollama").model = None,
        "ollama.keep_alive_secs" => group_mut(cfg, "ollama").keep_alive_secs = None,
        "ollama.num_ctx" => group_mut(cfg, "ollama").num_ctx = None,
        "ollama.num_gpu" => group_mut(cfg, "ollama").num_gpu = None,
        "ollama.timeout_secs" => group_mut(cfg, "ollama").timeout_secs = None,
        "compact.trigger_tokens" => cfg.compact.trigger_tokens = None,
        "compact.trigger_ratio" => cfg.compact.trigger_ratio = None,
        "model.context_window" => {
            if let Some(m) = cfg.model.as_mut() {
                m.context_window = None;
            }
        }
        "model.reasoning_effort" => {
            if let Some(m) = cfg.model.as_mut() {
                m.reasoning_effort = None;
            }
        }
        "hooks.enabled" => cfg.hooks.enabled = None,
        "plugins.profile" => cfg.plugins.profile = zhuye_protocol::PluginProfile::default(),
        "prompt_guard.enabled" => cfg.prompt_guard = None,
        _ => return Err(format!("unknown key '{key}'; run `zhuye-cli config ls`")),
    }
    Ok(())
}

/// 读当前配置键值（对凭据脱敏）。
pub fn current_value_of(cfg: &ZhuyeConfig, key: &str) -> String {
    let v = match key {
        "active.group" => cfg.active.group.clone().unwrap_or_default(),
        "active.credential" => cfg.active.credential.clone().unwrap_or_default(),
        "active.max_iterations" => cfg
            .active
            .max_iterations
            .map_or_else(String::new, |v| v.to_string()),
        "active.persona" => cfg
            .active
            .persona
            .map_or_else(|| "true".into(), |v| v.to_string()),
        "anthropic.api_key" => group_opt(cfg, "anthropic")
            .api_key
            .as_deref()
            .map_or_else(String::new, redact_key),
        "anthropic.base_url" => group_opt(cfg, "anthropic").base_url.unwrap_or_default(),
        "anthropic.model" => group_opt(cfg, "anthropic").model.unwrap_or_default(),
        "anthropic.timeout_secs" => group_opt(cfg, "anthropic")
            .timeout_secs
            .map_or_else(String::new, |v| v.to_string()),
        "openai.api_key" => group_opt(cfg, "openai")
            .api_key
            .as_deref()
            .map_or_else(String::new, redact_key),
        "openai.base_url" => group_opt(cfg, "openai").base_url.unwrap_or_default(),
        "openai.model" => group_opt(cfg, "openai").model.unwrap_or_default(),
        "openai.timeout_secs" => group_opt(cfg, "openai")
            .timeout_secs
            .map_or_else(String::new, |v| v.to_string()),
        "google.api_key" => group_opt(cfg, "google")
            .api_key
            .as_deref()
            .map_or_else(String::new, redact_key),
        "google.base_url" => group_opt(cfg, "google").base_url.unwrap_or_default(),
        "google.model" => group_opt(cfg, "google").model.unwrap_or_default(),
        "google.timeout_secs" => group_opt(cfg, "google")
            .timeout_secs
            .map_or_else(String::new, |v| v.to_string()),
        "ollama.base_url" => group_opt(cfg, "ollama").base_url.unwrap_or_default(),
        "ollama.api_key" => group_opt(cfg, "ollama")
            .api_key
            .map_or_else(String::new, |k| redact_key(&k)),
        "ollama.model" => group_opt(cfg, "ollama").model.unwrap_or_default(),
        "ollama.keep_alive_secs" => group_opt(cfg, "ollama")
            .keep_alive_secs
            .map_or_else(String::new, |v| v.to_string()),
        "ollama.num_ctx" => group_opt(cfg, "ollama")
            .num_ctx
            .map_or_else(String::new, |v| v.to_string()),
        "ollama.num_gpu" => group_opt(cfg, "ollama")
            .num_gpu
            .map_or_else(String::new, |v| v.to_string()),
        "ollama.timeout_secs" => group_opt(cfg, "ollama")
            .timeout_secs
            .map_or_else(String::new, |v| v.to_string()),
        "compact.trigger_tokens" => cfg
            .compact
            .trigger_tokens
            .map_or_else(String::new, |v| v.to_string()),
        "compact.trigger_ratio" => cfg
            .compact
            .trigger_ratio
            .map_or_else(String::new, |v| v.to_string()),
        "model.context_window" => cfg
            .model
            .as_ref()
            .and_then(|m| m.context_window)
            .map_or_else(String::new, |v| v.to_string()),
        "model.reasoning_effort" => cfg
            .model
            .as_ref()
            .and_then(|m| m.reasoning_effort.clone())
            .unwrap_or_default(),
        "hooks.enabled" => cfg
            .hooks
            .enabled
            .clone()
            .map_or_else(String::new, |v| v.join(",")),
        "plugins.profile" => cfg.plugins.profile.as_str().to_string(),
        "prompt_guard.enabled" => cfg
            .prompt_guard
            .as_ref()
            .and_then(|s| s.enabled)
            .map_or_else(|| "true".into(), |v| v.to_string()),
        _ => return "(unknown)".into(),
    };
    if v.is_empty() { "<unset>".into() } else { v }
}

/// 对 TOML 文本中涉及凭据、OAuth、Header 和 Env 的字段进行脱敏。
pub fn redact_toml(s: &str) -> String {
    let Ok(mut value) = s.parse::<toml::Value>() else {
        return "# unable to render redacted configuration\n".into();
    };
    redact_toml_value(&mut value, false);
    toml::to_string_pretty(&value)
        .unwrap_or_else(|_| "# unable to render redacted configuration\n".into())
}

fn redact_toml_value(value: &mut toml::Value, hide_all: bool) {
    match value {
        toml::Value::String(s) if hide_all => *s = "[redacted]".into(),
        toml::Value::Array(items) => {
            for item in items {
                redact_toml_value(item, hide_all);
            }
        }
        toml::Value::Table(table) => {
            for (key, value) in table {
                let normalized = key.to_ascii_lowercase().replace('-', "_");
                let sensitive = matches!(
                    normalized.as_str(),
                    "token" | "password" | "authorization" | "secret"
                ) || normalized.ends_with("_token")
                    || normalized.ends_with("_secret")
                    || normalized.ends_with("_password")
                    || normalized.ends_with("_key");
                if !hide_all && normalized == "api_key" {
                    if let toml::Value::String(s) = value {
                        *s = redact_key(s);
                    }
                } else {
                    redact_toml_value(
                        value,
                        hide_all || sensitive || normalized == "headers" || normalized == "env",
                    );
                }
            }
        }
        _ => {}
    }
}

/// 隐藏密钥中间字符（保留首尾各 3 字符）。
pub fn redact_key(k: &str) -> String {
    let n = k.chars().count();
    if n <= 7 {
        return "*".repeat(n.max(1));
    }
    let prefix: String = k.chars().take(3).collect();
    let suffix: String = k
        .chars()
        .rev()
        .take(3)
        .collect::<String>()
        .chars()
        .rev()
        .collect();
    format!("{prefix}…{suffix}")
}

fn parse_u64(s: &str, key: &str) -> Result<u64, String> {
    s.parse().map_err(|e| format!("invalid u64 for {key}: {e}"))
}

fn parse_u32(s: &str, key: &str) -> Result<u32, String> {
    s.parse().map_err(|e| format!("invalid u32 for {key}: {e}"))
}

fn parse_i64(s: &str, key: &str) -> Result<i64, String> {
    s.parse().map_err(|e| format!("invalid i64 for {key}: {e}"))
}

fn parse_bool(s: &str, key: &str) -> Result<bool, String> {
    match s.trim().to_ascii_lowercase().as_str() {
        "true" | "1" | "yes" => Ok(true),
        "false" | "0" | "no" => Ok(false),
        _ => Err(format!(
            "invalid bool '{s}' for {key} (expected true|false|1|0|yes|no)"
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redact_key_and_toml_work() {
        assert_eq!(redact_key("sk-abcdefghij"), "sk-…hij");
        assert_eq!(redact_key("short"), "*****");
        let input = r#"[anthropic]
api_key = "sk-secret-1234567890"
model = "claude-3-5-sonnet-latest"
"#;
        let out = redact_toml(input);
        assert!(out.contains("api_key = \"sk-…890\""), "got: {out}");
        assert!(!out.contains("sk-secret-1234567890"));
    }

    #[test]
    fn set_and_unset_roundtrip() {
        let mut cfg = ZhuyeConfig::default();
        apply_set(&mut cfg, "google.api_key", "AIza-test-1234").unwrap();
        apply_set(&mut cfg, "google.model", "gemini-2.5-flash").unwrap();
        assert_eq!(current_value_of(&cfg, "google.model"), "gemini-2.5-flash");
        assert_eq!(current_value_of(&cfg, "google.api_key"), "AIz…234");
        apply_unset(&mut cfg, "google.model").unwrap();
        assert_eq!(current_value_of(&cfg, "google.model"), "<unset>");
        apply_set(&mut cfg, "plugins.profile", "pure").unwrap();
        assert_eq!(current_value_of(&cfg, "plugins.profile"), "pure");
        apply_unset(&mut cfg, "plugins.profile").unwrap();
        assert_eq!(current_value_of(&cfg, "plugins.profile"), "standard");
        assert!(apply_set(&mut cfg, "plugins.profile", "invalid").is_err());
        assert!(apply_set(&mut cfg, "nope", "x").is_err());
    }

    #[test]
    fn compact_trigger_ratio_roundtrip_preserves_trigger_tokens() {
        let mut cfg = ZhuyeConfig::default();
        apply_set(&mut cfg, "compact.trigger_ratio", "0.75").unwrap();
        assert_eq!(current_value_of(&cfg, "compact.trigger_ratio"), "0.75");
        apply_set(&mut cfg, "compact.trigger_tokens", "32000").unwrap();
        assert_eq!(cfg.compact.trigger_tokens, Some(32_000));
        assert_eq!(
            cfg.compact.trigger_ratio,
            Some(0.75),
            "设置 trigger_tokens 时不得覆盖清空 trigger_ratio"
        );
        apply_unset(&mut cfg, "compact.trigger_ratio").unwrap();
        assert_eq!(cfg.compact.trigger_ratio, None);
        assert_eq!(current_value_of(&cfg, "compact.trigger_ratio"), "<unset>");
        assert!(apply_set(&mut cfg, "compact.trigger_ratio", "not_a_float").is_err());
    }
}
