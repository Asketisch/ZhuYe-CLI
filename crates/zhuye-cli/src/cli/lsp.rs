//! `zhuye-cli lsp ...` —— 列出与校验 LSP server 配置。

use zhuye_config::{ZhuyeConfig, load_default};

use super::util::truncate_chars;

/// `zhuye-cli lsp list` —— 列出已配置的 LSP server。
pub fn list() -> anyhow::Result<()> {
    let cfg = load_default();
    print_servers(&cfg);
    Ok(())
}

/// 共享的打印逻辑，便于单测直接复用。
pub(crate) fn print_servers(cfg: &ZhuyeConfig) {
    if cfg.lsp_servers.servers.is_empty() {
        println!(
            "(no [lsp_servers.*] configured; add a section like:\n  [lsp_servers.rust]\n  command = \"rust-analyzer\"\n  file_patterns = [{{ glob = \"**/*.rs\", language_id = \"rust\" }}])"
        );
        return;
    }
    println!(
        "{:<16}  {:<24}  {:<8}  patterns",
        "name", "command", "timeout"
    );
    let mut names: Vec<_> = cfg.lsp_servers.servers.keys().collect();
    names.sort();
    for name in names {
        let entry = &cfg.lsp_servers.servers[name];
        let timeout = entry
            .timeout_ms
            .map_or_else(|| "30000ms".into(), |t| format!("{t}ms"));
        let patterns: Vec<String> = entry
            .file_patterns
            .iter()
            .map(|p| format!("{}:{}", p.glob, p.language_id))
            .collect();
        println!(
            "{:<16}  {:<24}  {:<8}  [{}]",
            name,
            truncate_chars(&entry.command, 24),
            timeout,
            patterns.join(", ")
        );
    }
}

/// `zhuye-cli lsp status <name>` —— 显示某 LSP server 的强类型校验结果。
pub fn status(name: &str) -> anyhow::Result<()> {
    let cfg = load_default();
    let entry = cfg
        .lsp_servers
        .servers
        .get(name)
        .ok_or_else(|| anyhow::anyhow!("lsp server '{name}' not configured"))?;
    println!("name    : {name}");
    println!("command : {}", entry.command);
    if !entry.args.is_empty() {
        println!("args    : {}", entry.args.join(" "));
    }
    if !entry.env.is_empty() {
        println!("env     :");
        for (k, v) in &entry.env {
            println!("    {k}={v}");
        }
    }
    println!("timeout : {}ms", entry.timeout_ms.unwrap_or(30_000));
    if let Some(root) = &entry.root_uri {
        println!("root_uri: {root}");
    }
    if let Some(opts) = &entry.initialization_options {
        println!("init_opts: {opts}");
    }
    println!("patterns:");
    for p in &entry.file_patterns {
        println!("    {} → {}", p.glob, p.language_id);
    }
    let shapes = cfg
        .lsp_server_configs()
        .map_err(|e| anyhow::anyhow!("config validation failed: {e}"))?;
    if let Some(shape) = shapes.iter().find(|s| s.name == name) {
        println!(
            "validated: ok ({} patterns, root_uri={:?})",
            shape.patterns.len(),
            shape.root_uri
        );
    }
    Ok(())
}
