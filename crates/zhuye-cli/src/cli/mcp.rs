//! `zhuye-cli mcp` —— 增删查测 MCP server 配置及精选 catalog 浏览。

use std::collections::HashMap;
use std::time::Duration;

use anyhow::{Context, bail};
use zhuye_config::{McpServerEntry, McpTransport, ZhuyeConfig};
use zhuye_mcp::{
    McpConnectionManager, McpLifecycleEvent, PkceAuthFlowRequest, curated_catalog, find_entry,
    install_hint, run_pkce_auth_flow,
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

/// 美化输出指定 MCP server 配置（默认对 headers / env / oauth.client_secret 脱敏）。
pub fn show(name: &str, reveal: bool) -> anyhow::Result<()> {
    let cfg = zhuye_config::load_default();
    show_in(&cfg, name, reveal)
}

/// 生成脱敏副本，避免 `mcp show` 默认把凭据明文打印到终端或日志。
fn redact_mcp_entry(entry: &McpServerEntry) -> McpServerEntry {
    let mut redacted = entry.clone();
    if let Some(headers) = redacted.headers.as_mut() {
        for v in headers.values_mut() {
            *v = "***".to_string();
        }
    }
    if let Some(env) = redacted.env.as_mut() {
        for v in env.values_mut() {
            *v = "***".to_string();
        }
    }
    if let Some(oauth) = redacted.oauth.as_mut() {
        if oauth.token.is_some() {
            oauth.token = Some("***".to_string());
        }
        if oauth.client_secret.is_some() {
            oauth.client_secret = Some("***".to_string());
        }
    }
    redacted
}

/// 在传入的 `ZhuyeConfig` 中检索并打印指定 server（`reveal=false` 时默认脱敏）。
pub fn show_in(cfg: &ZhuyeConfig, name: &str, reveal: bool) -> anyhow::Result<()> {
    let entry = cfg
        .mcp_servers
        .servers
        .get(name)
        .ok_or_else(|| anyhow::anyhow!("MCP server '{name}' not found"))?;
    let rendered = if reveal {
        toml::to_string_pretty(entry).context("serialize MCP server entry")?
    } else {
        toml::to_string_pretty(&redact_mcp_entry(entry)).context("serialize MCP server entry")?
    };
    println!("[mcp_servers.{name}]");
    print!("{rendered}");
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

/// 为远程 HTTP/SSE MCP server 执行 OAuth PKCE 登录并保存令牌至 secrets。
pub async fn auth(name: &str) -> anyhow::Result<()> {
    let cfg = zhuye_config::load_default();
    let secrets_dir = zhuye_config::default_secrets_dir();
    let allow_browser = std::env::var_os("ZHUYE_NO_BROWSER").is_none();
    auth_with_config(
        &cfg,
        &secrets_dir,
        name,
        allow_browser,
        Duration::from_secs(180),
        |_| {},
    )
    .await?;
    println!("OAuth token saved to secrets store for MCP server '{name}'.");
    Ok(())
}

/// 可测试的核心 OAuth PKCE 授权实现：显式传入配置与 secrets 目录。
pub(crate) async fn auth_with_config<F>(
    cfg: &ZhuyeConfig,
    secrets_dir: &std::path::Path,
    name: &str,
    allow_browser: bool,
    timeout: Duration,
    on_url: F,
) -> anyhow::Result<zhuye_mcp::OAuthToken>
where
    F: FnOnce(&str),
{
    let entry = cfg
        .mcp_servers
        .servers
        .get(name)
        .ok_or_else(|| anyhow::anyhow!("server '{name}' not in config"))?;
    if !matches!(entry.transport, McpTransport::Http | McpTransport::Sse) {
        bail!(
            "server '{name}' uses {:?}; `zhuye-cli mcp auth` only applies to HTTP/SSE servers",
            entry.transport
        );
    }
    let url = entry
        .url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| anyhow::anyhow!("server '{name}' missing `url`"))?
        .to_string();
    let oauth = entry.oauth.as_ref();
    let req = PkceAuthFlowRequest {
        server_name: name.to_string(),
        resource_url: url,
        authorization_url: oauth.and_then(|o| o.authorization_url.clone()),
        token_url: oauth.and_then(|o| o.token_url.clone()),
        client_id: oauth.and_then(|o| o.client_id.clone()),
        client_secret: oauth.and_then(|o| o.client_secret.clone()),
        scope: oauth.and_then(|o| o.scope.clone()),
        timeout,
    };
    let token = run_pkce_auth_flow(req, secrets_dir, |auth_url| {
        println!("Open this URL in your browser to authorize MCP server '{name}':\n{auth_url}");
        if allow_browser {
            open_browser_best_effort(auth_url);
        }
        on_url(auth_url);
    })
    .await
    .map_err(|e| anyhow::anyhow!("MCP OAuth authorization failed for '{name}': {e}"))?;
    Ok(token)
}

fn open_browser_best_effort(url: &str) {
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("open").arg(url).spawn();
    #[cfg(target_os = "linux")]
    let _ = std::process::Command::new("xdg-open").arg(url).spawn();
    #[cfg(target_os = "windows")]
    let _ = std::process::Command::new("cmd")
        .args(["/C", "start", "", url])
        .spawn();
}

#[cfg(test)]
mod tests {
    use super::*;

    /// PKCE `mcp auth` 完整闭环测试：端点 + 动态回调 + 令牌交换并加密持久化至 secrets。
    #[tokio::test]
    async fn mcp_auth_completes_pkce_and_persists_secret() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let token_addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            if let Ok((mut sock, _)) = listener.accept().await {
                let mut buf = vec![0u8; 4096];
                let _ = sock.read(&mut buf).await;
                let json = r#"{"access_token":"pkce-access-99","refresh_token":"pkce-ref-99","expires_in":3600}"#;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
                    json.len(),
                    json
                );
                let _ = sock.write_all(resp.as_bytes()).await;
                let _ = sock.shutdown().await;
            }
        });

        let mut cfg = ZhuyeConfig::default();
        cfg.mcp_servers.servers.insert(
            "remote".into(),
            McpServerEntry {
                oauth: Some(zhuye_config::schema::McpOAuthEntry {
                    // 修复原因/依据：v0.1.34 起 oauth.rs 对 authorization_url 执行 fail-closed DNS 校验，
                    // 单测改用本地回环地址（与 token_url 一致）避免依赖公网 DNS 解析占位域名 auth.example.com。
                    authorization_url: Some(format!("http://{token_addr}/authorize")),
                    token_url: Some(format!("http://{token_addr}/token")),
                    client_id: Some("cli-id".into()),
                    scope: Some("read write".into()),
                    ..Default::default()
                }),
                transport: McpTransport::Http,
                command: None,
                args: None,
                env: None,
                url: Some("https://mcp.example.com".into()),
                headers: None,
                timeout_ms: Some(5_000),
                always_load: None,
            },
        );

        let secrets_tmp = tempfile::tempdir().unwrap();
        let (url_tx, url_rx) = tokio::sync::oneshot::channel::<String>();
        let auth_fut = auth_with_config(
            &cfg,
            secrets_tmp.path(),
            "remote",
            false,
            Duration::from_secs(5),
            move |u| {
                let _ = url_tx.send(u.to_string());
            },
        );
        let sim_browser = tokio::spawn(async move {
            let auth_url = url_rx.await.unwrap();
            let query = auth_url.split_once('?').unwrap().1;
            let mut redirect_uri = String::new();
            let mut state = String::new();
            for kv in query.split('&') {
                if let Some((k, v)) = kv.split_once('=') {
                    let dec = v
                        .replace("%3A", ":")
                        .replace("%3a", ":")
                        .replace("%2F", "/")
                        .replace("%2f", "/");
                    if k == "redirect_uri" {
                        redirect_uri = dec;
                    } else if k == "state" {
                        state = dec;
                    }
                }
            }
            assert!(redirect_uri.starts_with("http://127.0.0.1:"));
            let hp = redirect_uri
                .strip_prefix("http://")
                .unwrap()
                .split_once('/')
                .unwrap()
                .0;
            let mut stream = tokio::net::TcpStream::connect(hp).await.unwrap();
            let req = format!(
                "GET /callback?code=auth-code-77&state={state} HTTP/1.1\r\nHost: {hp}\r\nConnection: close\r\n\r\n"
            );
            stream.write_all(req.as_bytes()).await.unwrap();
        });

        let (tok_res, _) = tokio::join!(auth_fut, sim_browser);
        let token = tok_res.expect("pkce flow succeeds");
        assert_eq!(token.access_token, "pkce-access-99");
        assert_eq!(token.refresh_token.as_deref(), Some("pkce-ref-99"));
        let stored = zhuye_mcp::load_oauth_token(secrets_tmp.path(), "remote")
            .unwrap()
            .expect("secret saved");
        assert_eq!(stored.access_token, "pkce-access-99");
    }

    #[test]
    fn redact_mcp_entry_masks_sensitive_fields() {
        let mut headers = HashMap::new();
        headers.insert("Authorization".into(), "Bearer super-secret".into());
        let mut env = HashMap::new();
        env.insert("API_TOKEN".into(), "tok-12345".into());
        let entry = McpServerEntry {
            oauth: Some(zhuye_config::schema::McpOAuthEntry {
                token: Some("bearer-tok".into()),
                authorization_url: Some("https://example.com/auth".into()),
                token_url: Some("https://example.com/token".into()),
                client_id: Some("cid".into()),
                client_secret: Some("csec-secret".into()),
                ..Default::default()
            }),
            transport: McpTransport::Http,
            command: None,
            args: None,
            env: Some(env),
            url: Some("https://example.com/mcp".into()),
            headers: Some(headers),
            timeout_ms: Some(10_000),
            always_load: None,
        };
        let redacted = redact_mcp_entry(&entry);
        assert_eq!(
            redacted
                .headers
                .as_ref()
                .unwrap()
                .get("Authorization")
                .map(String::as_str),
            Some("***")
        );
        assert_eq!(
            redacted
                .env
                .as_ref()
                .unwrap()
                .get("API_TOKEN")
                .map(String::as_str),
            Some("***")
        );
        assert_eq!(
            redacted.oauth.as_ref().unwrap().token.as_deref(),
            Some("***")
        );
        assert_eq!(
            redacted.oauth.as_ref().unwrap().client_secret.as_deref(),
            Some("***")
        );
        assert_eq!(
            redacted.oauth.as_ref().unwrap().client_id.as_deref(),
            Some("cid")
        );
    }
}
