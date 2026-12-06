//! `zhuye-cli mcp` —— 增删查测 MCP server 配置及精选 catalog 浏览。

use std::collections::HashMap;
use std::time::Duration;

use anyhow::{Context, bail};
use zhuye_config::{McpServerEntry, McpTransport, ZhuyeConfig};
use zhuye_mcp::{
    McpConnectionManager, McpLifecycleEvent, curated_catalog, find_entry, install_hint,
};

use super::login;
use super::util::truncate_chars;

/// 列出已配置的 MCP server。
pub fn ls() -> anyhow::Result<()> {
    let cfg = zhuye_config::load_default();
    if cfg.mcp_servers.servers.is_empty() {
        println!("(no MCP servers configured)");
        return Ok(());
    }
    println!("{:<18}  {:<8}  {:<10}  target", "name", "type", "timeout");
    let mut names: Vec<_> = cfg.mcp_servers.servers.keys().collect();
    names.sort();
    for name in names {
        let e = &cfg.mcp_servers.servers[name];
        let kind = match e.transport {
            McpTransport::Stdio => "stdio",
            McpTransport::Http => "http",
            McpTransport::Sse => "sse",
        };
        let timeout = format!("{}ms", e.timeout_ms.unwrap_or(30_000));
        let target = match e.transport {
            McpTransport::Stdio => {
                let cmd = e.command.as_deref().unwrap_or("");
                let args = e.args.as_deref().unwrap_or(&[]);
                if args.is_empty() {
                    cmd.to_string()
                } else {
                    format!("{cmd} {}", args.join(" "))
                }
            }
            McpTransport::Http | McpTransport::Sse => e.url.as_deref().unwrap_or("").to_string(),
        };
        println!(
            "{:<18}  {:<8}  {:<10}  {}",
            truncate_chars(name, 18),
            kind,
            timeout,
            truncate_chars(&target, 48)
        );
    }
    Ok(())
}

/// 新增一条 MCP server 配置（stdio 或 http 互斥）。
pub fn add(
    name: &str,
    command: Option<String>,
    args: Vec<String>,
    url: Option<String>,
    headers: Vec<String>,
    timeout_ms: u64,
) -> anyhow::Result<()> {
    if name.trim().is_empty() {
        bail!("MCP server name cannot be empty");
    }
    let (transport, parsed_command, parsed_args, parsed_url, parsed_headers) = match (command, url)
    {
        (Some(cmd), None) => (
            McpTransport::Stdio,
            Some(cmd),
            (!args.is_empty()).then_some(args),
            None,
            None,
        ),
        (None, Some(u)) => {
            let mut map = HashMap::new();
            for h in headers {
                let (k, v) = h
                    .split_once(':')
                    .with_context(|| format!("header must be 'Key: Value', got '{h}'"))?;
                map.insert(k.trim().to_string(), v.trim().to_string());
            }
            (
                McpTransport::Http,
                None,
                None,
                Some(u),
                (!map.is_empty()).then_some(map),
            )
        }
        (Some(_), Some(_)) => bail!("--command and --url are mutually exclusive"),
        (None, None) => bail!("must provide either --command (stdio) or --url (http)"),
    };

    let mut cfg = login::load_for_update()?;
    if cfg.mcp_servers.servers.contains_key(name) {
        bail!("MCP server '{name}' already exists (remove it first to overwrite)");
    }
    cfg.mcp_servers.servers.insert(
        name.to_string(),
        McpServerEntry {
            oauth: None,
            transport,
            command: parsed_command,
            args: parsed_args,
            env: None,
            url: parsed_url,
            headers: parsed_headers,
            timeout_ms: Some(timeout_ms),
            always_load: None,
        },
    );
    let path = login::save_config(&cfg)?;
    println!("added MCP server '{name}' to {}", path.display());
    Ok(())
}

/// 删除已配置的 MCP server。
pub fn remove(name: &str) -> anyhow::Result<()> {
    let mut cfg = login::load_for_update()?;
    if cfg.mcp_servers.servers.remove(name).is_none() {
        bail!("MCP server '{name}' not found");
    }
    let path = login::save_config(&cfg)?;
    println!("removed MCP server '{name}' from {}", path.display());
    Ok(())
}

/// 美化输出指定 MCP server 配置。
pub fn show(name: &str) -> anyhow::Result<()> {
    let cfg = zhuye_config::load_default();
    show_in(&cfg, name)
}

/// 在传入的 `ZhuyeConfig` 中检索并打印指定 server。
pub fn show_in(cfg: &ZhuyeConfig, name: &str) -> anyhow::Result<()> {
    let entry = cfg
        .mcp_servers
        .servers
        .get(name)
        .ok_or_else(|| anyhow::anyhow!("MCP server '{name}' not found"))?;
    let s = toml::to_string_pretty(entry).context("serialize MCP server entry")?;
    println!("[mcp_servers.{name}]");
    print!("{s}");
    Ok(())
}

/// 启动并测试 MCP server 连通性及工具列表。
pub async fn test(name: &str) -> anyhow::Result<()> {
    let cfg = zhuye_config::load_default();
    let shapes = cfg
        .mcp_server_configs()
        .map_err(|e| anyhow::anyhow!("MCP config invalid: {e}"))?;
    let shape = shapes
        .into_iter()
        .find(|s| s.name == name)
        .ok_or_else(|| anyhow::anyhow!("MCP server '{name}' not configured"))?;
    let mut runtime_cfg: zhuye_mcp::McpServerConfig = shape.into();
    if runtime_cfg.timeout > Duration::from_secs(10) {
        runtime_cfg.timeout = Duration::from_secs(10);
    }

    let (tx, _rx) = tokio::sync::mpsc::channel::<McpLifecycleEvent>(16);
    let mgr = McpConnectionManager::new(tx);
    let handle = mgr
        .start_server(runtime_cfg)
        .await
        .with_context(|| format!("failed to connect MCP server '{name}'"))?;
    let tools = mgr
        .server_tool_snapshot(name)
        .await
        .unwrap_or_else(|| handle.tools.clone());
    println!("✓ MCP server '{name}' connected ({} tool(s)):", tools.len());
    for t in &tools {
        println!(
            "  - {}: {}",
            t.original_name,
            truncate_chars(&t.description, 72)
        );
    }
    Ok(())
}

/// 列出内置精选 MCP catalog。
pub fn registry_ls() -> anyhow::Result<()> {
    println!("{:<18}  {:<12}  description", "id", "category");
    for entry in curated_catalog() {
        println!(
            "{:<18}  {:<12}  {}",
            entry.id, entry.category, entry.description
        );
    }
    Ok(())
}

/// 查看某 catalog 条目的安装命令提示。
pub fn registry_show(id: &str) -> anyhow::Result<()> {
    let entry =
        find_entry(id).ok_or_else(|| anyhow::anyhow!("MCP registry entry '{id}' not found"))?;
    println!("{}", install_hint(&entry));
    Ok(())
}
