//! `zhuye-cli plugin ...` —— 安装 / 列出 / 查看 / 启停 / 卸载插件与 marketplace。

pub mod marketplace;
pub mod release;

use std::collections::HashSet;
use std::path::Path;

use anyhow::{Context, anyhow, bail};
use zhuye_plugin::state::PluginScope;
use zhuye_plugin::{InstalledPluginsFile, PluginId, PluginManager, PluginManifest};

use super::login;
use super::util::truncate_chars;

/// CLI `plugin marketplace add --from` 参数类型。
#[derive(Debug, Clone, Copy, clap::ValueEnum)]
pub enum MarketplaceSourceKind {
    Github,
    Git,
    Url,
    File,
    Directory,
}

fn plugins_root() -> anyhow::Result<std::path::PathBuf> {
    zhuye_plugin::default_plugins_root()
        .ok_or_else(|| anyhow!("HOME unset; cannot locate plugins dir"))
}

fn marketplaces_path() -> anyhow::Result<std::path::PathBuf> {
    zhuye_plugin::default_marketplaces_path()
        .ok_or_else(|| anyhow!("HOME unset; cannot locate marketplaces file"))
}

/// 从本地路径安装插件，或按 `<plugin>@<marketplace>` 从已知 marketplace 安装。
///
/// 本地路径可以是插件目录,也可以是 `.tar.gz`/`.tgz` 独立插件归档(指针
/// 62ddd352 / v0.1.21 起,引擎 `PluginManager::install_local` 安全解包:防
/// zip-slip / 拒绝软硬链接 / 恢复 `bin/` 可执行位,归档内定位唯一插件根目录);
/// `.zip` 显式拒绝并提示改用 `.tar.gz` 直装。归档直装行为锚点见 C22。
///
/// **裸名 = Release 平台下载**(`cli/plugin/release.rs`):不含路径分隔符、
/// 不含 `@`、非归档后缀且本地不存在同名路径的输入,按本机 target triple 从
/// GitHub Release 下载对应 `.tar.gz`(sha256 fail-closed 校验)后交给
/// `install_local` 直装,行为锚点见 C23。
pub async fn install(path: &Path, scope: PluginScope) -> anyhow::Result<()> {
    let root = plugins_root()?;
    let mut mgr = PluginManager::load(&root)?;

    let raw = path.to_string_lossy();
    if let Some((plugin_name, mkt_name_str)) = raw.split_once('@')
        && !path.exists()
    {
        let mkt_name = zhuye_plugin::MarketplaceName::parse(mkt_name_str)
            .map_err(|e| anyhow!("invalid marketplace name '{mkt_name_str}': {e}"))?;
        let mp_path = marketplaces_path()?;
        let known = marketplace::load_known_marketplaces(&mp_path)?;
        let entry = known.marketplaces.get(&mkt_name).ok_or_else(|| {
            anyhow!(
                "marketplace '{mkt_name}' not found; run `zhuye-cli plugin marketplace add` first"
            )
        })?;
        let report = mgr.install_from_marketplace(
            &known,
            &entry.install_location,
            &mkt_name,
            plugin_name,
            scope,
        )?;
        render_install_report(&report, mkt_name.as_str());
        if !report.is_success() {
            bail!("plugin install completed with errors");
        }
        return Ok(());
    }

    // 裸名 = Release 平台下载(本地同名路径/归档语义优先,存在即走下方 install_local)。
    let bare_name = !raw.contains('/')
        && !raw.contains('\\')
        && !raw.ends_with(".tar.gz")
        && !raw.ends_with(".tgz");
    if bare_name && !path.exists() {
        return release::install_from_release(&raw, scope).await;
    }

    let (id, entry) = mgr
        .install_local(path, &zhuye_plugin::MarketplaceName::inline(), scope)
        .with_context(|| format!("install failed from {}", path.display()))?;
    println!(
        "installed {} (v{}, scope={}) -> {}",
        id,
        entry.version,
        scope_label(entry.scope),
        entry.install_path.display()
    );
    Ok(())
}

fn render_install_report(report: &zhuye_plugin::InstallReport, marketplace: &str) {
    for (id, entry) in &report.installed {
        println!(
            "installed {} (v{}, scope={}, mkt={}) -> {}",
            id,
            entry.version,
            scope_label(entry.scope),
            marketplace,
            entry.install_path.display()
        );
    }
    for f in &report.failed {
        eprintln!("failed {}: {}", f.target, f.error);
    }
}

/// 列出已安装插件与配置文件中启用态。
pub fn list() -> anyhow::Result<()> {
    let root = plugins_root()?;
    let mgr = PluginManager::load(&root)?;
    let cfg = zhuye_config::load_default();
    let enabled_set: HashSet<String> = cfg.plugins.enabled_plugins.iter().cloned().collect();
    let items = mgr.list_with_enabled(&enabled_set);
    if items.is_empty() {
        println!(
            "(no plugins installed under {}; run `zhuye-cli plugin install <path>`)",
            root.display()
        );
        return Ok(());
    }
    println!(
        "{:<32}  {:<10}  {:<8}  {:<10}  path",
        "id", "version", "scope", "enabled"
    );
    for (id, entry, on) in items {
        println!(
            "{:<32}  {:<10}  {:<8}  {:<10}  {}",
            truncate_chars(id.as_str(), 32),
            truncate_chars(&entry.version, 10),
            scope_label(entry.scope),
            if on { "enabled" } else { "disabled" },
            entry.install_path.display()
        );
    }
    Ok(())
}

/// 显示插件元数据详情。
pub fn info(id_str: &str) -> anyhow::Result<()> {
    let root = plugins_root()?;
    let mgr = PluginManager::load(&root)?;
    let id = parse_id(id_str)?;
    let entry = mgr
        .lookup_entry(&id)
        .ok_or_else(|| anyhow!("plugin '{id}' not installed"))?;
    let cfg = zhuye_config::load_default();
    let enabled = cfg.plugins.enabled_plugins.iter().any(|p| p == id.as_str());
    println!("id          : {id}");
    println!("name        : {}", id.name());
    println!("marketplace : {}", id.marketplace());
    println!("version     : {}", entry.version);
    println!("scope       : {}", scope_label(entry.scope));
    println!("enabled     : {enabled}");
    println!("install_path: {}", entry.install_path.display());
    println!("installed_at: {}", entry.installed_at);
    if let Some(manifest_path) = PluginManifest::find_in_dir(&entry.install_path)
        && let Ok(manifest) = PluginManifest::from_path(&manifest_path)
        && let Some(desc) = manifest.description
    {
        println!("description : {desc}");
    }
    let _ = std::mem::size_of::<InstalledPluginsFile>();
    Ok(())
}

/// 在 `config.toml` 中启用插件。
pub fn enable(id_str: &str) -> anyhow::Result<()> {
    let id = parse_id(id_str)?;
    let key = id.to_string();
    let mut cfg = login::load_for_update()?;
    if !zhuye_plugin::is_bundled_plugin(id.name()) {
        let root = plugins_root()?;
        let mgr = PluginManager::load(&root)?;
        if mgr.lookup_entry(&id).is_none() {
            bail!("plugin '{id}' is not installed");
        }
    }
    cfg.plugins
        .disabled_plugins
        .retain(|p| p != id.name() && p != &key);
    if !cfg.plugins.enabled_plugins.iter().any(|p| p == &key) {
        cfg.plugins.enabled_plugins.push(key.clone());
    }
    let path = login::save_config(&cfg)?;
    println!("enabled {key} (written to {})", path.display());
    Ok(())
}

/// 在 `config.toml` 中停用插件（bundled 插件同时记入 `disabled_plugins`）。
pub fn disable(id_str: &str) -> anyhow::Result<()> {
    let id = parse_id(id_str)?;
    let key = id.to_string();
    let mut cfg = login::load_for_update()?;
    let removed_enabled = {
        let before = cfg.plugins.enabled_plugins.len();
        cfg.plugins
            .enabled_plugins
            .retain(|p| p != &key && p != id.name());
        cfg.plugins.enabled_plugins.len() != before
    };
    let added_disabled = if zhuye_plugin::is_bundled_plugin(id.name()) {
        let bare = id.name().to_string();
        if !cfg
            .plugins
            .disabled_plugins
            .iter()
            .any(|p| p == &bare || p == &key)
        {
            cfg.plugins.disabled_plugins.push(bare);
            true
        } else {
            false
        }
    } else {
        false
    };
    if !removed_enabled && !added_disabled {
        println!("plugin {key} already disabled (no-op)");
        return Ok(());
    }
    let path = login::save_config(&cfg)?;
    println!("disabled {key} (updated {})", path.display());
    Ok(())
}

/// 卸载指定 scope 的插件并从配置文件中移除启停记录。
pub fn uninstall(id_str: &str, scope: PluginScope, yes: bool) -> anyhow::Result<()> {
    let root = plugins_root()?;
    let mut mgr = PluginManager::load(&root)?;
    let id = parse_id(id_str)?;
    if mgr.lookup_entry(&id).is_none() {
        return Err(anyhow!("plugin '{id}' not installed"));
    }
    if !yes {
        eprint!(
            "Uninstall plugin '{id}' (scope={})? [y/N] ",
            scope_label(scope)
        );
        std::io::Write::flush(&mut std::io::stderr()).ok();
        let mut line = String::new();
        std::io::stdin().read_line(&mut line).ok();
        if !matches!(line.trim().to_lowercase().as_str(), "y" | "yes") {
            println!("aborted");
            return Ok(());
        }
    }
    let mut cfg = login::load_for_update()?;
    mgr.uninstall(&id, scope)
        .with_context(|| format!("uninstall failed for {id}"))?;

    let key = id.to_string();
    let before = cfg.plugins.enabled_plugins.len() + cfg.plugins.disabled_plugins.len();
    cfg.plugins.enabled_plugins.retain(|p| p != &key);
    cfg.plugins.disabled_plugins.retain(|p| p != &key);
    if cfg.plugins.enabled_plugins.len() + cfg.plugins.disabled_plugins.len() != before {
        login::save_config(&cfg)?;
    }
    println!("uninstalled {id}");
    Ok(())
}

/// 输出插件清单 `plugin.toml` 原文。
pub fn show_manifest(id_str: &str) -> anyhow::Result<()> {
    let root = plugins_root()?;
    let mgr = PluginManager::load(&root)?;
    let id = parse_id(id_str)?;
    let entry = mgr
        .lookup_entry(&id)
        .ok_or_else(|| anyhow!("plugin '{id}' not installed"))?;
    let manifest_path = entry.install_path.join("plugin.toml");
    if !manifest_path.exists() {
        return Err(anyhow!(
            "manifest missing at {}; plugin cache may be corrupted",
            manifest_path.display()
        ));
    }
    let text = std::fs::read_to_string(&manifest_path)
        .with_context(|| format!("read {}", manifest_path.display()))?;
    println!("[{}]", manifest_path.display());
    print!("{text}");
    Ok(())
}

fn format_marketplace_source(src: &zhuye_plugin::manifest::MarketplaceSource) -> String {
    use zhuye_plugin::manifest::MarketplaceSource;
    match src {
        MarketplaceSource::Github { repo, .. } => format!("github:{repo}"),
        MarketplaceSource::Git { url, .. } => format!("git:{url}"),
        MarketplaceSource::Url { url, .. } => format!("url:{url}"),
        MarketplaceSource::File { path } => format!("file:{}", path.display()),
        MarketplaceSource::Directory { path } => format!("directory:{}", path.display()),
    }
}

fn parse_id(s: &str) -> anyhow::Result<PluginId> {
    PluginId::parse_user_input(s).map_err(|e| anyhow!("invalid plugin id '{s}': {e}"))
}

fn scope_label(scope: PluginScope) -> &'static str {
    match scope {
        PluginScope::Managed => "managed",
        PluginScope::User => "user",
        PluginScope::Project => "project",
        PluginScope::Local => "local",
    }
}
