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

/// 解析不同安装作用域对应的插件根目录：`Project` 落在 `<cwd>/.zhuye/plugins`。
pub(super) fn plugins_root_for_scope(scope: PluginScope) -> anyhow::Result<std::path::PathBuf> {
    if scope == PluginScope::Project {
        let cwd = std::env::current_dir().context("cannot determine current working directory")?;
        return Ok(cwd.join(".zhuye").join("plugins"));
    }
    plugins_root()
}

/// 加载全局插件管理器并合并当前工作区 `<cwd>/.zhuye/plugins` 中的项目级插件。
fn load_manager_with_workspace() -> anyhow::Result<(PluginManager, std::path::PathBuf)> {
    let root = plugins_root()?;
    let cwd = std::env::current_dir().ok();
    let mgr = PluginManager::load_with_workspace(&root, cwd.as_deref())
        .with_context(|| format!("failed to load PluginManager at {}", root.display()))?;
    Ok((mgr, root))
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
/// 不含 `@`、非归档后缀且本地不存在同名路径的输入,委托引擎
/// `zhuye_plugin::install_from_release` 从 `Asketisch/ZhuYe-Plugins` 浮动
/// `catalog` Release(`plugins-index.json`)解析独立 tag 并下载 `.tar.gz`,
/// 强制对照 `SHA256SUMS.txt` 校验后直装(行为锚点见 C23/C24)。
pub async fn install(path: &Path, scope: PluginScope) -> anyhow::Result<()> {
    let root = plugins_root_for_scope(scope)?;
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

/// 列出已安装插件与内建 bundled 插件（含启用状态与 profile）。
pub fn list() -> anyhow::Result<()> {
    let (mgr, root) = load_manager_with_workspace()?;
    let cfg = zhuye_config::load_default();
    let enabled_set: HashSet<String> = cfg.plugins.enabled_plugins.iter().cloned().collect();
    let items = mgr.list_with_enabled(&enabled_set);
    if items.is_empty() {
        println!(
            "(no plugins installed under {}; run `zhuye-cli plugin install <path>`)",
            root.display()
        );
    } else {
        println!(
            "{:<32}  {:<10}  {:<8}  {:<10}  path",
            "id", "version", "scope", "enabled"
        );
        for (id, entry, on) in items {
            let disabled = cfg.plugins.is_disabled(id.name());
            let status = if disabled {
                "disabled"
            } else if on {
                "enabled"
            } else {
                "installed"
            };
            println!(
                "{:<32}  {:<10}  {:<8}  {:<10}  {}",
                truncate_chars(id.as_str(), 32),
                truncate_chars(&entry.version, 10),
                scope_label(entry.scope),
                status,
                entry.install_path.display()
            );
        }
    }
    println!();
    println!("Builtin bundled plugins (profile={}):", cfg.plugins.profile);
    println!(
        "{:<20}  {:<10}  {:<10}  {:<10}",
        "name", "default", "status", "source"
    );
    for &(name, default_on) in zhuye_plugin::BUNDLED_PLUGIN_DEFAULTS {
        let active = zhuye_plugin::bundled_plugin_enabled_with_profile(
            name,
            cfg.plugins.profile,
            &cfg.plugins.enabled_plugins,
            &cfg.plugins.disabled_plugins,
        );
        let status = if active {
            "enabled"
        } else if cfg.plugins.is_disabled(name) {
            "disabled"
        } else {
            "off"
        };
        let def_label = if default_on { "on" } else { "off" };
        println!("{:<20}  {:<10}  {:<10}  builtin", name, def_label, status);
    }
    Ok(())
}

/// 显示插件元数据详情（支持外部已安装插件与内建 bundled 插件）。
pub fn info(id_str: &str) -> anyhow::Result<()> {
    let (mgr, _root) = load_manager_with_workspace()?;
    let target = parse_id_or_bundled(id_str)?;
    let cfg = zhuye_config::load_default();
    if let Some(id) = target.full_id.as_ref()
        && let Some(entry) = mgr.lookup_entry(id)
    {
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
        return Ok(());
    }
    if zhuye_plugin::is_bundled_plugin(&target.short_name) {
        let name = &target.short_name;
        let default_on = zhuye_plugin::bundled_plugin_default_on(name);
        let active = zhuye_plugin::bundled_plugin_enabled_with_profile(
            name,
            cfg.plugins.profile,
            &cfg.plugins.enabled_plugins,
            &cfg.plugins.disabled_plugins,
        );
        println!("id              : {name}@builtin");
        println!("scope           : builtin");
        println!("profile         : {}", cfg.plugins.profile);
        println!("default_enabled : {default_on}");
        println!(
            "status          : {}",
            if active { "enabled" } else { "disabled" }
        );
        println!("explicit_disable: {}", cfg.plugins.is_disabled(name));
        return Ok(());
    }
    Err(anyhow!("plugin '{}' not installed", target.display))
}

/// 在 `config.toml` 中启用已安装插件或内建 bundled 插件；
/// 自动按短名清理 `disabled_plugins` 中的残留禁用条目，并在 `pure` 预设下补写入白名单。
pub fn enable(id_str: &str) -> anyhow::Result<()> {
    let target = parse_id_or_bundled(id_str)?;
    let is_bundled = zhuye_plugin::is_bundled_plugin(&target.short_name);
    let (mgr, _root) = load_manager_with_workspace()?;
    let installed = target
        .full_id
        .as_ref()
        .is_some_and(|id| mgr.lookup_entry(id).is_some());
    if !installed && !is_bundled {
        bail!(
            "plugin '{}' is not installed; run `zhuye-cli plugin install <path>` first",
            target.display
        );
    }

    let mut cfg = login::load_for_update()?;
    let mut changed = false;

    // 按短名移除禁用残留，防止手写裸名 `plan-mode` 后再 `enable plan-mode@builtin` 留残。
    let before_disabled = cfg.plugins.disabled_plugins.len();
    cfg.plugins
        .disabled_plugins
        .retain(|p| p.split('@').next() != Some(target.short_name.as_str()));
    if cfg.plugins.disabled_plugins.len() != before_disabled {
        changed = true;
    }

    let need_enabled_entry = installed
        || !zhuye_plugin::bundled_plugin_default_on(&target.short_name)
        || cfg.plugins.profile == zhuye_protocol::PluginProfile::Pure;
    if need_enabled_entry {
        let entry_key = target
            .full_id
            .as_ref()
            .map_or_else(|| target.short_name.clone(), ToString::to_string);
        let already = if is_bundled {
            cfg.plugins
                .enabled_plugins
                .iter()
                .any(|p| p.split('@').next() == Some(target.short_name.as_str()))
        } else {
            cfg.plugins.enabled_plugins.iter().any(|p| p == &entry_key)
        };
        if !already {
            cfg.plugins.enabled_plugins.push(entry_key);
            changed = true;
        }
    }

    if changed {
        let path = login::save_config(&cfg)?;
        println!("enabled {} (written to {})", target.display, path.display());
    } else {
        println!(
            "enabled {} (config.toml already up to date)",
            target.display
        );
    }
    Ok(())
}

/// 在 `config.toml` 中停用插件（支持裸名与 `<name>@builtin`；所有内建插件均写入 `disabled_plugins`）。
pub fn disable(id_str: &str) -> anyhow::Result<()> {
    let target = parse_id_or_bundled(id_str)?;
    let is_bundled = zhuye_plugin::is_bundled_plugin(&target.short_name);
    let mut cfg = login::load_for_update()?;
    let removed_enabled = {
        let before = cfg.plugins.enabled_plugins.len();
        if is_bundled {
            cfg.plugins
                .enabled_plugins
                .retain(|p| p.split('@').next() != Some(target.short_name.as_str()));
        } else if let Some(id) = &target.full_id {
            let key = id.to_string();
            cfg.plugins.enabled_plugins.retain(|p| p != &key);
        }
        cfg.plugins.enabled_plugins.len() != before
    };
    let added_disabled = if is_bundled {
        if !cfg.plugins.is_disabled(&target.short_name) {
            cfg.plugins
                .disabled_plugins
                .push(target.storage_disable_key.clone());
            true
        } else {
            false
        }
    } else {
        false
    };
    if !removed_enabled && !added_disabled {
        println!("plugin {} already disabled (no-op)", target.display);
        return Ok(());
    }
    let path = login::save_config(&cfg)?;
    println!("disabled {} (updated {})", target.display, path.display());
    Ok(())
}

/// 卸载指定 scope 的插件并从配置文件中移除启停记录。
pub fn uninstall(id_str: &str, scope: PluginScope, yes: bool) -> anyhow::Result<()> {
    let root = plugins_root_for_scope(scope)?;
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

/// 输出插件清单原文（支持 `plugin.toml` / `.claude-plugin/plugin.json` 与 `@builtin` 内建插件）。
pub fn show_manifest(id_str: &str) -> anyhow::Result<()> {
    let (mgr, _root) = load_manager_with_workspace()?;
    let target = parse_id_or_bundled(id_str)?;
    let cfg = zhuye_config::load_default();
    if let Some(entry) = target.full_id.as_ref().and_then(|id| mgr.lookup_entry(id)) {
        let manifest_path = PluginManifest::find_in_dir(&entry.install_path).ok_or_else(|| {
            anyhow!(
                "manifest missing under {}; expected plugin.toml or .claude-plugin/plugin.json",
                entry.install_path.display()
            )
        })?;
        let text = std::fs::read_to_string(&manifest_path)
            .with_context(|| format!("read {}", manifest_path.display()))?;
        println!("[{}]", manifest_path.display());
        print!("{text}");
        return Ok(());
    }
    if zhuye_plugin::is_bundled_plugin(&target.short_name) {
        let name = &target.short_name;
        let default_on = zhuye_plugin::bundled_plugin_default_on(name);
        let active = zhuye_plugin::bundled_plugin_enabled_with_profile(
            name,
            cfg.plugins.profile,
            &cfg.plugins.enabled_plugins,
            &cfg.plugins.disabled_plugins,
        );
        println!("[builtin:{name}@builtin]");
        println!("name = \"{name}\"");
        println!("scope = \"builtin\"");
        println!("profile = \"{}\"", cfg.plugins.profile);
        println!("default_enabled = {default_on}");
        println!("enabled = {active}");
        if let Some(cfg_val) = cfg.plugins.config.get(name) {
            println!("config = {cfg_val}");
        }
        return Ok(());
    }
    Err(anyhow!("plugin '{}' not installed", target.display))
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

struct ParsedPluginTarget {
    full_id: Option<PluginId>,
    short_name: String,
    display: String,
    storage_disable_key: String,
}

/// 解析 `<name>@<marketplace>` 或裸内建插件名（如 `"plan-mode"`）。
fn parse_id_or_bundled(s: &str) -> anyhow::Result<ParsedPluginTarget> {
    if !s.contains('@') && zhuye_plugin::is_bundled_plugin(s) {
        let full_id = PluginId::parse_user_input(&format!("{s}@builtin")).ok();
        return Ok(ParsedPluginTarget {
            full_id,
            short_name: s.to_string(),
            display: s.to_string(),
            storage_disable_key: s.to_string(),
        });
    }
    let id = parse_id(s)?;
    let short_name = id.name().to_string();
    let display = id.to_string();
    Ok(ParsedPluginTarget {
        storage_disable_key: display.clone(),
        full_id: Some(id),
        short_name,
        display,
    })
}

fn scope_label(scope: PluginScope) -> &'static str {
    match scope {
        PluginScope::Managed => "managed",
        PluginScope::User => "user",
        PluginScope::Project => "project",
        PluginScope::Local => "local",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::util::test_home::lock_home;
    use tempfile::TempDir;

    #[test]
    fn bundled_plugin_list_info_disable_enable_round_trip() {
        let home = TempDir::new().unwrap();
        let _guard = lock_home(home.path());

        // 1. list / info 直接支持内建默认开启插件（不要求 installed_plugins.json）。
        list().unwrap();
        info("plan-mode").unwrap();
        info("smart-prompt@builtin").unwrap();

        // 2. 裸名 disable 将其写入 disabled_plugins。
        disable("plan-mode").unwrap();
        let cfg = zhuye_config::load_default();
        assert!(cfg.plugins.is_disabled("plan-mode"));

        // 3. 带 @builtin 后缀 enable 清除裸名禁用残留，恢复启用。
        enable("plan-mode@builtin").unwrap();
        let cfg2 = zhuye_config::load_default();
        assert!(!cfg2.plugins.is_disabled("plan-mode"));

        // 4. Pure 预设下 enable 应将其写入 enabled_plugins 白名单。
        let mut pure_cfg = zhuye_config::load_default();
        pure_cfg.plugins.profile = zhuye_protocol::PluginProfile::Pure;
        login::save_config(&pure_cfg).unwrap();
        enable("plan-mode").unwrap();
        let cfg3 = zhuye_config::load_default();
        assert!(
            cfg3.plugins
                .enabled_plugins
                .iter()
                .any(|p| p.split('@').next() == Some("plan-mode"))
        );
    }

    #[test]
    fn show_manifest_handles_claude_plugin_json_and_builtin() {
        let home = TempDir::new().unwrap();
        let _guard = lock_home(home.path());

        show_manifest("plan-mode@builtin").unwrap();

        let root = home.path().join("ext_claude_plugin");
        std::fs::create_dir_all(root.join(".claude-plugin")).unwrap();
        std::fs::write(
            root.join(".claude-plugin/plugin.json"),
            r#"{"name":"ext-c","version":"1.2.3","author":"Tester"}"#,
        )
        .unwrap();
        let plugins_dir = plugins_root().unwrap();
        std::fs::create_dir_all(&plugins_dir).unwrap();
        let mut reg = InstalledPluginsFile::new();
        reg.upsert(
            PluginId::new("ext-c", "mkt").unwrap(),
            zhuye_plugin::state::InstallationEntry {
                scope: PluginScope::User,
                install_path: root,
                version: "1.2.3".into(),
                installed_at: zhuye_plugin::state_now(),
                last_updated: zhuye_plugin::state_now(),
                git_commit_sha: None,
                checksum_sha256: None,
                // 本地安装(非 Release 下载)无目录摘要,与引擎侧语义一致(None 跳过启用时核对)。
                dir_checksum_sha256: None,
            },
        );
        std::fs::write(
            plugins_dir.join("installed_plugins.json"),
            serde_json::to_string_pretty(&reg).unwrap(),
        )
        .unwrap();
        show_manifest("ext-c@mkt").unwrap();
    }

    #[test]
    fn plugins_root_for_scope_routes_project_to_workspace_dir() {
        let cwd = std::env::current_dir().unwrap();
        let project_root = plugins_root_for_scope(PluginScope::Project).unwrap();
        assert_eq!(project_root, cwd.join(".zhuye").join("plugins"));
    }
}
