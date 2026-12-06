//! `zhuye-cli plugin marketplace ...` 与 `skill install` 实现。

use std::path::Path;

use anyhow::{Context, anyhow, bail};
use zhuye_plugin::manifest::{MarketplaceManifest, MarketplaceSource};
use zhuye_plugin::marketplace::{MarketplaceFetchRouter, MarketplaceUpdater};
use zhuye_plugin::{KnownMarketplace, KnownMarketplacesFile};

use super::super::util::truncate_chars;
use super::{MarketplaceSourceKind, format_marketplace_source, marketplaces_path, plugins_root};

/// 列出已知 marketplace。
pub fn marketplace_ls() -> anyhow::Result<()> {
    let mp_path = marketplaces_path()?;
    let file = load_known_marketplaces(&mp_path)?;
    if file.marketplaces.is_empty() {
        println!(
            "(no marketplaces configured; run `zhuye-cli plugin marketplace add <name> --from ...`)"
        );
        return Ok(());
    }
    println!(
        "{:<24}  {:<36}  {:<11}  location",
        "name", "source", "auto_update"
    );
    let mut names: Vec<_> = file.marketplaces.keys().collect();
    names.sort();
    for name in names {
        let m = &file.marketplaces[name];
        println!(
            "{:<24}  {:<36}  {:<11}  {}",
            truncate_chars(name.as_str(), 24),
            truncate_chars(&format_marketplace_source(&m.source), 36),
            m.auto_update,
            m.install_location.display()
        );
    }
    Ok(())
}

/// 添加并拉取一个 marketplace（支持 github / git / url / file / directory 五种来源）。
#[allow(clippy::too_many_arguments)]
pub async fn marketplace_add(
    name: &str,
    kind: MarketplaceSourceKind,
    repo: Option<String>,
    url: Option<String>,
    ref_: Option<String>,
    sha: Option<String>,
    path: Option<String>,
) -> anyhow::Result<()> {
    let name_parsed = zhuye_plugin::MarketplaceName::parse(name)
        .map_err(|e| anyhow!("invalid marketplace name '{name}': {e}"))?;
    let source = match kind {
        MarketplaceSourceKind::Github => {
            let repo =
                repo.ok_or_else(|| anyhow!("--repo <owner/repo> is required for --from github"))?;
            MarketplaceSource::Github {
                repo,
                r#ref: ref_,
                sha,
            }
        }
        MarketplaceSourceKind::Git => {
            let url = url.ok_or_else(|| anyhow!("--url <git-url> is required for --from git"))?;
            MarketplaceSource::Git {
                url,
                r#ref: ref_,
                sha,
                path,
            }
        }
        MarketplaceSourceKind::Url => {
            let url = url.ok_or_else(|| anyhow!("--url <http-url> is required for --from url"))?;
            MarketplaceSource::Url {
                url,
                headers: Default::default(),
            }
        }
        MarketplaceSourceKind::File => {
            let p = path.ok_or_else(|| anyhow!("--path <file> is required for --from file"))?;
            MarketplaceSource::File { path: p.into() }
        }
        MarketplaceSourceKind::Directory => {
            let p = path.ok_or_else(|| anyhow!("--path <dir> is required for --from directory"))?;
            MarketplaceSource::Directory { path: p.into() }
        }
    };

    let root = plugins_root()?;
    let cache_dir = root.join("marketplaces").join(name_parsed.as_str());
    let router = MarketplaceFetchRouter::new();
    let materialized = router
        .fetch(&source, &cache_dir)
        .await
        .with_context(|| format!("fetch marketplace '{name}'"))?;
    let _manifest_path = MarketplaceManifest::find_in_dir(&materialized).ok_or_else(|| {
        anyhow!(
            "fetched marketplace '{name}' has no .claude-plugin/marketplace.json under {}",
            materialized.display()
        )
    })?;

    let mp_path = marketplaces_path()?;
    let mut known = load_known_marketplaces(&mp_path)?;
    known.upsert(
        name_parsed.clone(),
        KnownMarketplace {
            source,
            install_location: materialized.clone(),
            last_updated: zhuye_plugin::state_now(),
            auto_update: true,
        },
    );
    write_known_marketplaces(&mp_path, &known)?;
    println!(
        "added marketplace '{}' -> {}",
        name_parsed,
        materialized.display()
    );
    Ok(())
}

/// 按 GitHub topic 搜索公开插件仓库。
pub async fn marketplace_discover(topic: &str, limit: usize) -> anyhow::Result<()> {
    let items = zhuye_plugin::marketplace::discover_by_topic(topic, limit).await?;
    if items.is_empty() {
        println!("(no repositories found for topic '{topic}')");
        return Ok(());
    }
    println!("{:<36}  {:>6}  description", "repo", "stars");
    for item in &items {
        println!(
            "{:<36}  {:>6}  {}",
            truncate_chars(&item.full_name, 36),
            item.stars,
            truncate_chars(item.description.as_deref().unwrap_or(""), 50)
        );
    }
    Ok(())
}

/// 从已知清单中删除 marketplace，并清理本地缓存目录。
pub fn marketplace_remove(name: &str) -> anyhow::Result<()> {
    let name_parsed = zhuye_plugin::MarketplaceName::parse(name)
        .map_err(|e| anyhow!("invalid marketplace name '{name}': {e}"))?;
    let mp_path = marketplaces_path()?;
    let mut known = load_known_marketplaces(&mp_path)?;
    let removed = known
        .remove(&name_parsed)
        .ok_or_else(|| anyhow!("marketplace '{name}' not found"))?;
    write_known_marketplaces(&mp_path, &known)?;
    if removed.install_location.starts_with(plugins_root()?) && removed.install_location.exists() {
        let _ = std::fs::remove_dir_all(&removed.install_location);
    }
    println!("removed marketplace '{name}'");
    Ok(())
}

/// 刷新单个或全部启用 `auto_update` 的 marketplace。
pub async fn marketplace_refresh(name: Option<&str>) -> anyhow::Result<()> {
    let mp_path = marketplaces_path()?;
    let mut f = load_known_marketplaces(&mp_path)?;
    let updater = MarketplaceUpdater::new();
    match name {
        Some(n) => {
            let name_parsed = zhuye_plugin::MarketplaceName::parse(n)
                .map_err(|e| anyhow!("invalid marketplace name '{n}': {e}"))?;
            let entry = f
                .marketplaces
                .get(&name_parsed)
                .ok_or_else(|| anyhow!("marketplace '{n}' not found"))?
                .clone();
            updater.refresh_one(&name_parsed, &entry).await?;
            if let Some(e_mut) = f.marketplaces.get_mut(&name_parsed) {
                e_mut.last_updated = zhuye_plugin::state_now();
            }
            write_known_marketplaces(&mp_path, &f)?;
            println!("refreshed marketplace '{n}' OK");
            Ok(())
        }
        None => {
            if f.marketplaces.is_empty() {
                println!("(no marketplaces configured)");
                return Ok(());
            }
            let outcomes = updater.refresh_all(&f).await;
            let mut any_failure = false;
            for (n, r) in outcomes {
                match r {
                    Ok(()) => {
                        if let Some(e_mut) = f.marketplaces.get_mut(&n) {
                            e_mut.last_updated = zhuye_plugin::state_now();
                        }
                        println!("refreshed marketplace '{n}' OK");
                    }
                    Err(e) => {
                        eprintln!("WARN: refresh marketplace '{n}' failed: {e}");
                        any_failure = true;
                    }
                }
            }
            write_known_marketplaces(&mp_path, &f)?;
            if any_failure {
                bail!("one or more marketplaces failed to refresh");
            }
            Ok(())
        }
    }
}

pub(crate) fn load_known_marketplaces(path: &Path) -> anyhow::Result<KnownMarketplacesFile> {
    if !path.exists() {
        return Ok(KnownMarketplacesFile::new());
    }
    let text = std::fs::read_to_string(path).with_context(|| format!("read {}", path.display()))?;
    serde_json::from_str(&text).with_context(|| format!("parse {}", path.display()))
}

pub(crate) fn write_known_marketplaces(
    path: &Path,
    f: &KnownMarketplacesFile,
) -> anyhow::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let json = serde_json::to_string_pretty(f)?;
    zhuye_fs::write_atomic(path, json.as_bytes())
        .with_context(|| format!("write {}", path.display()))?;
    Ok(())
}

/// 从 GitHub 仓库（含 `SKILL.md`）安装技能到本地技能目录。
pub async fn skill_install(repo: &str, dir: Option<&str>) -> anyhow::Result<()> {
    let out_dir = match dir {
        Some(d) => std::path::PathBuf::from(d),
        None => zhuye_config::data_path_or_relative(&["skills"]),
    };
    let installed = zhuye_skills::install_from_github(repo, &out_dir)
        .await
        .map_err(|e| anyhow!("{e}"))?;
    println!(
        "skill installed at {} (repo {repo}); it will be picked up on the next session bootstrap.",
        installed.display()
    );
    Ok(())
}
