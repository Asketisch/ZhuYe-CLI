//! `zhuye-cli login` —— 将 LLM provider 凭据写入 `~/.zhuye/config.toml`。
//!
//! 同时为 `config` / `mcp` / `plugin` 等写配置的子命令提供共享
//! `load_for_update`、`save_config` 与 `write_config_to`（原子写盘）。

use std::io::{IsTerminal, Read};
use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use zhuye_config::{ModelGroupSection, ZhuyeConfig, default_config_path};

/// 写入指定 provider 组的 API key 到 `~/.zhuye/config.toml`。
pub fn run(provider: &str, api_key: Option<String>, force: bool) -> anyhow::Result<()> {
    let group_id = normalize_provider(provider)?;
    let endpoint = group_id;

    let key = match api_key {
        Some(k) => k,
        None => read_key_from_stdin(group_id)?,
    };
    let key = key.trim().to_string();
    if key.is_empty() {
        bail!("empty api_key for provider '{group_id}'");
    }
    if !force && key.len() < 8 && endpoint != "ollama" {
        bail!(
            "api_key for '{group_id}' looks suspiciously short ({} chars); pass --force to write anyway",
            key.len()
        );
    }

    let mut cfg = load_for_update()?;
    if let Some(g) = cfg.model_group.iter_mut().find(|g| g.id == group_id) {
        g.api_key = Some(key);
        if g.endpoint.is_empty() {
            g.endpoint = endpoint.to_string();
        }
    } else {
        cfg.model_group.push(ModelGroupSection {
            id: group_id.to_string(),
            endpoint: endpoint.to_string(),
            api_key: Some(key),
            ..Default::default()
        });
    }
    if cfg.active.group.is_none() {
        cfg.active.group = Some(group_id.to_string());
    }

    let path = save_config(&cfg)?;
    println!("saved credentials for '{group_id}' to {}", path.display());
    Ok(())
}

fn normalize_provider(raw: &str) -> anyhow::Result<&'static str> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "anthropic" => Ok("anthropic"),
        "openai" => Ok("openai"),
        "ollama" | "local" => Ok("ollama"),
        "google" | "gemini" => Ok("google"),
        other => bail!(
            "unknown provider '{other}' (supported: anthropic | openai | ollama | local | google)"
        ),
    }
}

fn read_key_from_stdin(provider: &str) -> anyhow::Result<String> {
    if std::io::stdin().is_terminal() {
        eprint!("Paste API key for {provider} (then Enter, Ctrl-D): ");
        std::io::Write::flush(&mut std::io::stderr()).ok();
    }
    const MAX_KEY_BYTES: u64 = 64 * 1024;
    let mut buf = String::new();
    std::io::stdin()
        .take(MAX_KEY_BYTES)
        .read_to_string(&mut buf)
        .context("read api_key from stdin")?;
    Ok(buf)
}

/// 读取当前配置文件用于修改（文件不存在时返回默认空配置；解析失败直接报错保护原文件）。
pub(crate) fn load_for_update() -> anyhow::Result<ZhuyeConfig> {
    let path = default_config_path().context("cannot locate config.toml")?;
    if !path.exists() {
        return Ok(ZhuyeConfig::default());
    }
    let text =
        std::fs::read_to_string(&path).with_context(|| format!("read {}", path.display()))?;
    zhuye_config::load_from_str(&text)
        .with_context(|| format!("invalid config at {}", path.display()))
}

/// 将 `cfg` 原子写入默认配置路径并收紧权限（Unix 0600）。
pub(crate) fn save_config(cfg: &ZhuyeConfig) -> anyhow::Result<PathBuf> {
    let path = default_config_path().context("cannot locate config.toml")?;
    write_config_to(cfg, &path)
}

/// 将 `cfg` 序列化为 TOML 并原子写入指定路径（Unix 下设 `0600` 权限保护凭据）。
pub fn write_config_to(cfg: &ZhuyeConfig, path: &Path) -> anyhow::Result<PathBuf> {
    let s = toml::to_string_pretty(cfg).context("serialize ZhuyeConfig")?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).with_context(|| format!("mkdir {}", parent.display()))?;
    }
    zhuye_fs::write_atomic(path, s.as_bytes())
        .with_context(|| format!("write {}", path.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
            .with_context(|| format!("chmod 0600 {}", path.display()))?;
    }
    Ok(path.to_path_buf())
}
