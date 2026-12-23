//! `zhuye-cli secrets` —— 加密密钥存储的 CLI 入口。
//!
//! 底层为 `zhuye_secrets::SecretStore`（AES-256-GCM + 机器派生密钥）。
//! 存储目录：`<data_dir>/secrets/`（受 `$ZHUYE_HOME` / `$HOME` 控制）。

use std::io::Read;

use anyhow::{Context, bail};
use zhuye_secrets::SecretStore;

/// 解析存储目录并打开 `SecretStore`。
fn open_store() -> anyhow::Result<SecretStore> {
    let dir = zhuye_config::data_dir()
        .ok_or_else(|| anyhow::anyhow!("cannot resolve data dir (HOME unset?)"))?
        .join("secrets");
    SecretStore::open(&dir).with_context(|| format!("open secret store at {}", dir.display()))
}

/// `secrets set <name>`：从 stdin 读取明文并加密落盘（空输入报错）。
pub fn set(name: &str) -> anyhow::Result<()> {
    const MAX_SECRET_BYTES: u64 = 64 * 1024;
    let mut plaintext = String::new();
    std::io::stdin()
        .take(MAX_SECRET_BYTES)
        .read_to_string(&mut plaintext)
        .context("read secret from stdin")?;
    let plaintext = match plaintext.strip_suffix('\n') {
        Some(s) => s.strip_suffix('\r').unwrap_or(s),
        None => plaintext.as_str(),
    };
    if plaintext.is_empty() {
        bail!("stdin is empty: nothing to store (echo the value into stdin)");
    }
    open_store()?.set(name, plaintext)?;
    println!("secret '{name}' stored");
    Ok(())
}

/// `secrets get <name>`：解密并输出明文到 stdout。
pub fn get(name: &str) -> anyhow::Result<()> {
    match open_store()?.get(name)? {
        Some(v) => {
            println!("{v}");
            Ok(())
        }
        None => bail!("secret not found: {name}"),
    }
}

/// `secrets list`：仅按字母序列出条目名，永不输出密钥值。
pub fn list() -> anyhow::Result<()> {
    let names = open_store()?.list()?;
    if names.is_empty() {
        println!("(no secrets)");
        return Ok(());
    }
    for n in names {
        println!("{n}");
    }
    Ok(())
}

/// `secrets delete <name> [--yes]`：删除加密密钥（默认交互确认）。
pub fn delete(name: &str, yes: bool) -> anyhow::Result<()> {
    let store = open_store()?;
    if store.get(name)?.is_none() {
        bail!("secret not found: {name}");
    }
    if !yes {
        eprint!("Delete secret '{name}'? [y/N] ");
        std::io::Write::flush(&mut std::io::stderr()).ok();
        use std::io::BufRead;
        let mut line = String::new();
        std::io::stdin().lock().take(1024).read_line(&mut line).ok();
        if !matches!(line.trim().to_lowercase().as_str(), "y" | "yes") {
            println!("aborted");
            return Ok(());
        }
    }
    let removed = store.delete(name)?;
    if removed {
        println!("secret '{name}' deleted");
    }
    Ok(())
}
