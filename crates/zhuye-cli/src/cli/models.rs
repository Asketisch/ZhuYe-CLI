//! `zhuye-cli models` —— 实时查询 / 挑选 provider 可用模型。

use std::sync::Arc;

use zhuye_config::{ZhuyeConfig, fetch_catalog, pick_free_model};
use zhuye_llm::{FreeModelRules, ModelRegistry};

/// provider 不支持清单或未配置活跃组时的约定退出码。
pub const EXIT_NO_LISTING: i32 = 2;
/// 清单内没有符合条件的模型时的约定退出码。
pub const EXIT_NO_MATCH: i32 = 3;

type ModelRow = (String, Option<bool>, Option<u32>, Option<String>);

/// `zhuye-cli models list` 参数。
#[derive(Debug, Clone)]
pub struct ListArgs {
    /// provider 组 id（缺省取 `[active].group`）。
    pub provider: Option<String>,
    /// 只列出免费模型。
    pub free_only: bool,
    /// 以 JSON 格式输出。
    pub json: bool,
    /// 清单接口超时（秒）。
    pub timeout_secs: Option<u64>,
}

/// `zhuye-cli models pick` 参数。
#[derive(Debug, Clone)]
pub struct PickArgs {
    /// provider 组 id（缺省取 `[active].group`）。
    pub provider: Option<String>,
    /// 只在免费模型中挑选。
    pub free_only: bool,
    /// id 子串偏好。
    pub prefer: Option<String>,
    /// 清单接口超时（秒）。
    pub timeout_secs: Option<u64>,
}

fn load_registry() -> anyhow::Result<(ZhuyeConfig, Arc<ModelRegistry>)> {
    let cfg = zhuye_config::load_default();
    let registry = Arc::new(ModelRegistry::new());
    cfg.apply_to_registry(&registry)
        .map_err(|e| anyhow::anyhow!("failed to build provider from config: {e}"))?;
    Ok((cfg, registry))
}

fn target_provider(cfg: &ZhuyeConfig, explicit: Option<&str>) -> anyhow::Result<String> {
    if let Some(p) = explicit.map(str::trim).filter(|p| !p.is_empty()) {
        return Ok(p.to_string());
    }
    cfg.active_group().ok_or_else(|| {
        anyhow::anyhow!("no active model group: set [active] group in config, or pass --provider")
    })
}

/// `zhuye-cli models list` —— 列出可用模型。
pub async fn list(args: ListArgs) -> anyhow::Result<i32> {
    let (cfg, registry) = load_registry()?;
    let provider = target_provider(&cfg, args.provider.as_deref())?;
    let timeout_secs = args.timeout_secs.unwrap_or(
        cfg.model_discovery
            .as_ref()
            .and_then(|d| d.timeout_secs)
            .unwrap_or(zhuye_config::DEFAULT_DISCOVERY_TIMEOUT_SECS),
    );

    let catalog = match fetch_catalog(&registry, &provider, timeout_secs).await {
        Ok(c) => c,
        Err(e) => {
            eprintln!("cannot fetch model list for provider '{provider}': {e}");
            return Ok(EXIT_NO_LISTING);
        }
    };

    let rules = cfg
        .model_discovery
        .as_ref()
        .map_or_else(FreeModelRules::default, |d| d.rules());

    let rows: Vec<ModelRow> = catalog
        .models
        .iter()
        .map(|m| {
            (
                m.id.clone(),
                rules.classify(m),
                m.context_window,
                m.owned_by.clone(),
            )
        })
        .filter(|(_, free, _, _)| !args.free_only || *free == Some(true))
        .collect();

    if args.json {
        let items: Vec<serde_json::Value> = rows
            .iter()
            .map(|(id, free, ctx, owner)| {
                serde_json::json!({
                    "id": id,
                    "free": free,
                    "context_window": ctx,
                    "owned_by": owner,
                })
            })
            .collect();
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "provider": provider,
                "total": catalog.models.len(),
                "matched": items.len(),
                "models": items,
            }))
            .unwrap_or_default()
        );
        return Ok(0);
    }

    if rows.is_empty() {
        println!("no models matched for provider '{provider}'");
        return Ok(EXIT_NO_MATCH);
    }

    println!("provider: {provider}");
    println!(
        "total:    {} model(s), matched: {}",
        catalog.models.len(),
        rows.len()
    );
    println!();
    println!("{:<52} {:<6} {:>10}  OWNER", "ID", "FREE", "CONTEXT");
    for (id, free, ctx, owner) in &rows {
        let free_cell = match free {
            Some(true) => "yes",
            Some(false) => "no",
            None => "?",
        };
        println!(
            "{:<52} {:<6} {:>10}  {}",
            id,
            free_cell,
            ctx.map_or_else(|| "-".to_string(), |c| c.to_string()),
            owner.as_deref().unwrap_or("-")
        );
    }
    Ok(0)
}

/// `zhuye-cli models pick` —— 挑选单个模型并输出其 id。
pub async fn pick(args: PickArgs) -> anyhow::Result<i32> {
    let (cfg, registry) = load_registry()?;
    let provider = target_provider(&cfg, args.provider.as_deref())?;
    let timeout_secs = args.timeout_secs.unwrap_or(
        cfg.model_discovery
            .as_ref()
            .and_then(|d| d.timeout_secs)
            .unwrap_or(zhuye_config::DEFAULT_DISCOVERY_TIMEOUT_SECS),
    );

    let catalog = match fetch_catalog(&registry, &provider, timeout_secs).await {
        Ok(c) => c,
        Err(e) => {
            eprintln!("cannot fetch model list for provider '{provider}': {e}");
            return Ok(EXIT_NO_LISTING);
        }
    };

    let picked = if args.free_only {
        let section = cfg.model_discovery.clone().unwrap_or_default();
        let section = zhuye_config::schema::ModelDiscoverySection {
            prefer: args.prefer.clone().or(section.prefer),
            ..section
        };
        pick_free_model(&catalog, &section)
    } else if let Some(sub) = args.prefer.as_deref().filter(|s| !s.is_empty()) {
        let sub_lc = sub.to_ascii_lowercase();
        let mut matches: Vec<_> = catalog
            .models
            .iter()
            .filter(|m| m.id.to_ascii_lowercase().contains(&sub_lc))
            .cloned()
            .collect();
        matches.sort_by(|a, b| a.id.cmp(&b.id));
        matches.into_iter().next().ok_or_else(|| {
            zhuye_config::ConfigError::Build(format!(
                "provider '{provider}' 中未找到匹配 '{sub}' 的模型"
            ))
        })
    } else {
        let mut sorted = catalog.models;
        sorted.sort_by(|a, b| a.id.cmp(&b.id));
        sorted.into_iter().next().ok_or_else(|| {
            zhuye_config::ConfigError::Build(format!("provider '{provider}' 的模型清单为空"))
        })
    };

    match picked {
        Ok(info) => {
            println!("{}", info.id);
            Ok(0)
        }
        Err(e) => {
            eprintln!("{e}");
            Ok(EXIT_NO_MATCH)
        }
    }
}

/// 供 `zhuye-cli doctor` 复用：检查清单可拉取性与免费模型数量。
pub async fn doctor_summary(cfg: &ZhuyeConfig, registry: &ModelRegistry) -> Option<String> {
    let provider = cfg.active_group()?;
    let timeout_secs = cfg
        .model_discovery
        .as_ref()
        .and_then(|d| d.timeout_secs)
        .unwrap_or(zhuye_config::DEFAULT_DISCOVERY_TIMEOUT_SECS);
    match fetch_catalog(registry, &provider, timeout_secs).await {
        Ok(catalog) => {
            let rules: FreeModelRules = cfg
                .model_discovery
                .as_ref()
                .map_or_else(FreeModelRules::default, |d| d.rules());
            let free_count = catalog
                .models
                .iter()
                .filter(|m| rules.classify(m) == Some(true))
                .count();
            Some(format!(
                "{free_count} free / {} total model(s) for '{provider}'",
                catalog.models.len()
            ))
        }
        Err(e) => Some(format!("model list unavailable for '{provider}': {e}")),
    }
}
