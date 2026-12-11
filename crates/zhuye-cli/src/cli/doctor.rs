//! `zhuye-cli doctor` —— 本地环境体检与生效配置 JSON 快照导出。

use std::sync::Arc;
use std::time::Duration;

use zhuye_config::default_config_path;
use zhuye_llm::ModelRegistry;

const OK: &str = "[ok]    ";
const WARN: &str = "[warn]  ";
const ERR: &str = "[err]   ";

/// 执行本地环境诊断；`dump_config = true` 时只输出生效配置 JSON。
pub async fn run(check_network: bool, dump_config: bool) -> anyhow::Result<()> {
    let cfg = zhuye_config::load_default();
    if dump_config {
        println!(
            "{}",
            serde_json::to_string_pretty(&dump_effective_config(&cfg))
                .expect("dump_effective_config 序列化不应失败")
        );
        return Ok(());
    }

    println!("ZhuYe-CLI doctor");
    println!("================");

    // 1. config.toml 检查
    match default_config_path() {
        Some(p) if p.exists() => match std::fs::read_to_string(&p) {
            Ok(s) => match zhuye_config::load_from_str(&s) {
                Ok(_) => println!("{OK} config    {}", p.display()),
                Err(e) => println!("{ERR} config    {} ({e})", p.display()),
            },
            Err(e) => println!("{ERR} config    {} ({e})", p.display()),
        },
        Some(p) => println!(
            "{WARN} config    not found at {} (using defaults)",
            p.display()
        ),
        None => println!("{WARN} config    cannot resolve $HOME"),
    }

    // 2. provider & model 摘要
    let registry = Arc::new(ModelRegistry::new());
    match cfg.apply_to_registry(&registry) {
        Ok(()) => {
            let group = cfg.active_group().unwrap_or_else(|| "(none)".into());
            let model = cfg.resolved_model_spec().unwrap_or_else(|| "(none)".into());
            println!("{OK} provider  group={group} model={model}");
        }
        Err(e) => println!("{ERR} provider  failed to build registry: {e}"),
    }

    // 3. rollout 会话统计
    let base = zhuye_rollout::path::default_base();
    match zhuye_rollout::index::list_sessions(&base) {
        Ok(list) => println!(
            "{OK} rollout   {} session(s) under {}",
            list.len(),
            base.display()
        ),
        Err(e) => println!("{WARN} rollout   {} ({e})", base.display()),
    }

    // 4. MCP & LSP 检查
    match cfg.mcp_server_configs() {
        Ok(list) if list.is_empty() => println!("[skip]   mcp       no [mcp_servers.*] configured"),
        Ok(list) => println!("{OK} mcp       {} server(s)", list.len()),
        Err(e) => println!("{WARN} mcp       config invalid: {e}"),
    }
    check_lsp(&cfg);
    check_plugins(&cfg);

    // 5. 构建工具链探测（有界超时）
    if let Some(v) = run_probe_with_timeout("rustc", &["--version"], Duration::from_secs(2)) {
        println!("{OK} rustc     {v}");
    } else {
        println!("[skip]   rustc     not available in PATH");
    }
    if let Some(v) = run_probe_with_timeout("git", &["--version"], Duration::from_secs(2)) {
        println!("{OK} git       {v}");
    }

    // 6. 集成与可选网络清单探测
    check_integration_stubs(&cfg);
    if check_network {
        if let Some(summary) = super::models::doctor_summary(&cfg, &registry).await {
            println!("{OK} models    {summary}");
        } else {
            println!("{WARN} models    no active provider configured");
        }
    }

    Ok(())
}

fn check_lsp(cfg: &zhuye_config::ZhuyeConfig) {
    match cfg.lsp_server_configs() {
        Ok(configs) if configs.is_empty() => {
            println!("[skip]   lsp       no [lsp_servers.*] configured");
        }
        Ok(configs) => {
            println!("{OK} lsp       {} server(s)", configs.len());
            for c in &configs {
                println!(
                    "         - {} cmd={} patterns={}",
                    c.name,
                    c.command,
                    c.patterns.len()
                );
            }
        }
        Err(e) => println!("{WARN} lsp       config invalid: {e}"),
    }
}

fn check_integration_stubs(cfg: &zhuye_config::ZhuyeConfig) {
    use zhuye_config::analytics_status_line;
    use zhuye_integration::notifications::WebhookNotifier;

    println!(
        "[stub]   notify    {}",
        WebhookNotifier::new(
            cfg.notifications
                .as_ref()
                .and_then(|n| n.webhook_url.clone())
        )
        .status_line()
    );
    // 引擎侧把 postgres 会话后端门控在 `[features] experimental`。
    // 本仓库已统一开启 experimental,但仍保留关闭分支以免镜像配置漂移时编译失败。
    #[cfg(feature = "experimental")]
    {
        use zhuye_stream::{PostgresSessionConfig, postgres_session};
        let pg = cfg.postgres_session.as_ref().and_then(|p| {
            p.database_url.as_ref().map(|u| PostgresSessionConfig {
                database_url: u.clone(),
                table_prefix: p.table_prefix.clone(),
                pool_size: 4,
            })
        });
        println!(
            "[stub]   postgres  {}",
            postgres_session::status_line(pg.as_ref())
        );
    }
    #[cfg(not(feature = "experimental"))]
    {
        let _ = &cfg.postgres_session;
        println!("[stub]   postgres  experimental feature disabled");
    }
    println!(
        "[v1.3]   analytics {}",
        analytics_status_line(cfg.analytics.as_ref())
    );
    println!(
        "[stub]   mcp-reg   {} catalog entries",
        zhuye_mcp::curated_catalog().len()
    );
    let audit = zhuye_integration::run_cargo_audit(None);
    println!("[stub]   security  {}", audit.summary);
}

fn check_plugins(cfg: &zhuye_config::ZhuyeConfig) {
    let enabled = cfg.plugins.enabled_plugins.len();
    let root = zhuye_plugin::default_plugins_root();
    let installed = root
        .as_ref()
        .and_then(|p| zhuye_plugin::PluginManager::load(p).ok())
        .map_or(0, |m| m.list_installed().len());
    if installed == 0 && enabled == 0 {
        println!("[skip]   plugins   none installed");
        return;
    }
    println!("{OK} plugins   installed={installed} enabled={enabled}");
    for id in &cfg.plugins.enabled_plugins {
        println!("         - {id} (enabled)");
    }
}

fn run_probe_with_timeout(cmd: &str, args: &[&str], timeout: Duration) -> Option<String> {
    use std::io::Read;
    use std::process::Stdio;

    let mut child = std::process::Command::new(cmd)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let deadline = std::time::Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => {
                let mut out = String::new();
                child.stdout.take()?.read_to_string(&mut out).ok()?;
                return Some(out.trim().to_string());
            }
            Ok(Some(_)) | Err(_) => return None,
            Ok(None) => {
                if std::time::Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    }
}

/// 生成当前生效配置的脱敏 JSON 快照（`doctor --dump-config` 与 TUI `/debug-config` 共用）。
pub(crate) fn dump_effective_config(cfg: &zhuye_config::ZhuyeConfig) -> serde_json::Value {
    use serde_json::json;

    let active_group = cfg.active_group();
    let model_spec = cfg.resolved_model_spec();

    fn cred_labels(
        creds: Option<&Vec<zhuye_config::schema::CredentialConfig>>,
    ) -> Vec<serde_json::Value> {
        creds.map_or_default(|list| {
            list.iter()
                .map(|c| {
                    json!({
                        "label": c.label,
                        "has_api_key": !c.api_key.is_empty(),
                        "has_base_url": c.base_url.is_some(),
                        "model": c.model,
                    })
                })
                .collect()
        })
    }

    let routing = cfg.routing.as_ref();
    let routing_json = json!({
        "main": routing.map(|r| json!({
            "primary": r.main.primary,
            "fallbacks": r.main.fallbacks,
            "weights": r.main.weights,
            "complexity": r.main.complexity.as_ref().map(|c| json!({
                "low": c.low, "medium": c.medium, "high": c.high,
                "xhigh": c.xhigh, "max": c.max, "ultra": c.ultra,
            })),
        })),
        "compact": routing.map(|r| json!({ "primary": r.compact.primary, "fallbacks": r.compact.fallbacks })),
        "subagent": routing.map(|r| json!({ "primary": r.subagent.primary, "fallbacks": r.subagent.fallbacks })),
    });

    let mcp: Vec<serde_json::Value> = match cfg.mcp_server_configs() {
        Ok(configs) => configs
            .iter()
            .map(|c| json!({ "name": c.name, "transport": c.transport }))
            .collect(),
        Err(_) => Vec::new(),
    };

    json!({
        "schema": "zhuye-dump-config/1",
        "version": env!("CARGO_PKG_VERSION"),
        "config_path": default_config_path().map(|p| p.display().to_string()),
        "data_dir": zhuye_config::data_path(&[]).map(|p| p.display().to_string()),
        "active": {
            "group": active_group,
            "credential": cfg.active.credential,
            "model_spec": model_spec,
            "max_iterations": cfg.active.max_iterations,
            "agents_md": cfg.active.agents_md,
            "bundled_skills": cfg.active.bundled_skills,
            "tools_allowlist": !cfg.active.tools.is_empty(),
            "disallowed_tools": cfg.active.disallowed_tools,
        },
        "model_groups": cfg.model_group.iter().map(|g| json!({
            "id": g.id,
            "endpoint": g.endpoint,
            "label": g.display_label(),
            "has_api_key": g.api_key.as_ref().is_some_and(|k| !k.is_empty()),
            "base_url": g.base_url,
            "model": g.model,
            "credentials": cred_labels(Some(&g.credentials)),
        })).collect::<Vec<_>>(),
        "routing": routing_json,
        "model": cfg.model.as_ref().map(|m| json!({
            "context_window": m.context_window,
            "reasoning_effort": m.reasoning_effort,
        })),
        "hooks": {
            "enabled": cfg.hooks.enabled,
            "disabled": cfg.hooks.disabled,
        },
        "mcp_servers": mcp,
        "lsp_servers": cfg.lsp_servers.servers.len(),
        "plugins": {
            "profile": cfg.plugins.profile.as_str(),
            "enabled_plugins": cfg.plugins.enabled_plugins,
            "disabled_plugins": cfg.plugins.disabled_plugins,
            "marketplaces": cfg.plugins.marketplaces.keys().cloned().collect::<Vec<_>>(),
        },
        "sandbox": json!({
            "os_level": cfg.sandbox.os_level,
            "allow_network": cfg.sandbox.allow_network,
            "writable_dirs_count": cfg.sandbox.writable_dirs.len(),
        }),
        "token_budget": cfg.token_budget.as_ref().and_then(|t| t.session_total_tokens),
        "effort": cfg.resolve_reasoning_effort().map(|e| e.as_str()),
        "subagent_specs": cfg.subagents.len(),
        "coordinator_enabled": cfg.coordinator.as_ref().map(|c| c.enabled),
        "compact_trigger_tokens": cfg.compact.trigger_tokens,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use zhuye_config::{ModelGroupSection, ZhuyeConfig, schema::CredentialConfig};

    #[tokio::test]
    async fn doctor_dump_config_redacts_secrets() {
        let mut cfg = ZhuyeConfig::default();
        cfg.model_group.push(ModelGroupSection {
            id: "openai".into(),
            endpoint: "openai".into(),
            api_key: Some("super-secret-token-value".into()),
            credentials: vec![CredentialConfig {
                label: "work".into(),
                api_key: "cred-secret-xyz".into(),
                base_url: None,
                model: None,
                weight: 1,
                quota: None,
                cooldown_override_secs: None,
                // OAuth 模式与附加头是 additive 新字段,脱敏测试用缺省。
                auth_mode: None,
                extra_headers: Default::default(),
            }],
            ..Default::default()
        });
        let dump = dump_effective_config(&cfg);
        assert_eq!(dump["plugins"]["profile"], "standard");
        let serialized = serde_json::to_string(&dump).unwrap();
        assert!(!serialized.contains("super-secret-token-value"));
        assert!(!serialized.contains("cred-secret-xyz"));
        assert_eq!(dump["model_groups"][0]["has_api_key"], true);
        assert_eq!(dump["model_groups"][0]["credentials"][0]["label"], "work");
        assert!(run(false, false).await.is_ok());
    }
}
