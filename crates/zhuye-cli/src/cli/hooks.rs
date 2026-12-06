//! `zhuye-cli hooks` —— 内置 hook 的启停持久化（`ls` / `enable` / `disable`）。
//!
//! 直接操作 `config.toml` 的 `[hooks].disabled` 数组，与 TUI `/hooks`
//! 共用 `change_disabled`（持 `.lock` 文件锁 + 保留原配置文件格式/注释）。

use anyhow::{Context, Result};
use zhuye_config::default_config_path;
use zhuye_hooks::config::HooksConfig;

/// `zhuye-cli hooks ls` —— 列出全部已注册 hook 及启停状态。
pub fn ls() -> Result<()> {
    let path = default_config_path().context("cannot locate config.toml")?;
    let (_, cfg) = read_config(&path)?;
    let engine = HooksConfig::from_zhuye_section(&cfg.hooks).build_engine();
    let names = engine.hook_names();
    if names.is_empty() {
        println!("(no hooks registered; check [hooks].enabled in config.toml)");
        return Ok(());
    }
    println!("{:<48}  state", "hook");
    for name in &names {
        let state = if engine.is_disabled(name) {
            "disabled"
        } else {
            "enabled"
        };
        println!("{name:<48}  {state}");
    }
    Ok(())
}

/// `zhuye-cli hooks disable <name>` —— 把 hook 名写入 `[hooks].disabled`。
pub fn disable(name: &str) -> Result<()> {
    if !change_disabled(name, true)? {
        println!("hook `{name}` already disabled (no-op)");
        return Ok(());
    }
    println!("disabled hook `{name}` (config.toml#hooks.disabled)");
    Ok(())
}

/// `zhuye-cli hooks enable <name>` —— 从 `[hooks].disabled` 移除。
pub fn enable(name: &str) -> Result<()> {
    if !change_disabled(name, false)? {
        println!("hook `{name}` not disabled (no-op)");
        return Ok(());
    }
    println!("enabled hook `{name}` (removed from config.toml#hooks.disabled)");
    Ok(())
}

fn read_config(path: &std::path::Path) -> Result<(String, zhuye_config::ZhuyeConfig)> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(error).with_context(|| format!("cannot read {}", path.display())),
    };
    let config = zhuye_config::load_from_str(&text)
        .with_context(|| format!("invalid config: {}", path.display()))?;
    Ok((text, config))
}

/// 通过文件锁保护读写，修改 `config.toml` 中 `[hooks].disabled`（与 TUI 共用）。
pub(crate) fn change_disabled(name: &str, disabled: bool) -> Result<bool> {
    let path = default_config_path().context("cannot locate config.toml")?;
    let parent = path.parent().context("config.toml has no parent")?;
    std::fs::create_dir_all(parent)?;
    let mut lock_path = path.as_os_str().to_os_string();
    lock_path.push(".lock");
    let lock = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(lock_path)?;
    fs2::FileExt::lock_exclusive(&lock).context("cannot lock config.toml")?;
    let (text, _) = read_config(&path)?;
    let mut document = text
        .parse::<toml_edit::DocumentMut>()
        .context("cannot edit config.toml")?;
    if document.get("hooks").is_none() {
        if !disabled {
            return Ok(false);
        }
        document["hooks"] = toml_edit::table();
    }
    let hooks = document["hooks"]
        .as_table_like_mut()
        .context("hooks must be a table")?;
    if hooks.get("disabled").is_none() {
        if !disabled {
            return Ok(false);
        }
        hooks.insert("disabled", toml_edit::value(toml_edit::Array::new()));
    }
    let list = hooks
        .get_mut("disabled")
        .and_then(toml_edit::Item::as_array_mut)
        .context("hooks.disabled must be an array")?;
    let present = list.iter().any(|value| value.as_str() == Some(name));
    if present == disabled {
        return Ok(false);
    }
    if disabled {
        list.push(name);
    } else {
        list.retain(|value| value.as_str() != Some(name));
    }
    zhuye_fs::write_atomic(&path, document.to_string().as_bytes())
        .with_context(|| format!("cannot write {}", path.display()))?;
    Ok(true)
}
