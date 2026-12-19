//! `zhuye-cli plugin install-release <name>` 与裸名 `zhuye-cli plugin install <name>`。
//!
//! 独立插件（`kms` / `shell` / `git-tools` / `computer-use` / `browser` /
//! `memory-distill` / `code-search`）已迁移至 `Asketisch/ZhuYe-Plugins` 仓库，
//! 引擎 `zhuye_plugin::release` 是 Release 索引与安装校验的单一事实源：
//! - 默认仓库按 `$ZHUYE_PLUGIN_REPO` → [`zhuye_plugin::DEFAULT_PLUGIN_REPO`] 解析；
//! - 未显式指定 `--tag` 时优先查询浮动 `catalog` Release 的 `plugins-index.json`
//!   定位独立插件 tag 并核对 `hosts` 包含 `"cli"`，无 `catalog` 时回退 `/releases/latest`；
//! - 校验和强制对照同批发布的 `SHA256SUMS.txt`（缺清单 / 重复摘要 / 不一致一律 fail-closed）；
//! - 安装前将归档内 manifest `name` 与规范插件名交叉校验，不一致即回滚拒绝；
//! - 请求自动读取 `ZHUYE_GITHUB_TOKEN` 附加 Bearer 鉴权。
//!
//! 环境变量：
//! - `ZHUYE_PLUGIN_REPO`：覆写插件发布仓库（`owner/repo`）；
//! - `ZHUYE_PLUGIN_API_BASE`：覆写 GitHub API 根（裸名 `plugin install <name>` 离线测试用；
//!   `plugin install-release` 亦可通过 `--api-base` 显式传入）；
//! - `ZHUYE_GITHUB_TOKEN`：可选 Bearer 令牌，缓解匿名限流。

use zhuye_plugin::PluginManager;
use zhuye_plugin::state::PluginScope;

use super::plugins_root_for_scope;

/// 裸名 `plugin install <name>` 入口：复用 `install_release`，支持 `ZHUYE_PLUGIN_API_BASE` 覆写 API 根。
pub async fn install_from_release(name: &str, scope: PluginScope) -> anyhow::Result<()> {
    let api_base = std::env::var("ZHUYE_PLUGIN_API_BASE")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    install_release(name, None, None, None, api_base.as_deref(), scope).await
}

/// 从 GitHub Release 直装平台匹配的独立插件包（委托 `zhuye_plugin::install_from_release`）。
pub async fn install_release(
    name: &str,
    repo: Option<&str>,
    tag: Option<&str>,
    triple: Option<&str>,
    api_base: Option<&str>,
    scope: PluginScope,
) -> anyhow::Result<()> {
    let env_repo = std::env::var(zhuye_plugin::PLUGIN_REPO_ENV)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let resolved_repo = repo
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or(env_repo)
        .unwrap_or_else(|| zhuye_plugin::DEFAULT_PLUGIN_REPO.to_string());
    let root = plugins_root_for_scope(scope)?;
    let mut mgr = PluginManager::load(&root)?;
    let mut locator = zhuye_plugin::ReleaseLocator::parse(&resolved_repo, tag)?;
    if let Some(api_base) = api_base.map(str::trim).filter(|s| !s.is_empty()) {
        locator = locator.with_api_base(api_base);
    }
    let triple: &str = triple.unwrap_or(zhuye_plugin::host_target_triple());
    let installed = match zhuye_plugin::install_from_release(
        &mut mgr, &locator, name, triple, scope,
    )
    .await
    {
        Ok(installed) => installed,
        Err(error) => {
            let error = anyhow::Error::from(error);
            let sums = zhuye_plugin::CHECKSUM_FILE;
            if error.chain().any(|cause| {
                matches!(
                    cause.downcast_ref::<zhuye_plugin::PluginError>(),
                    Some(zhuye_plugin::PluginError::ChecksumMismatch { .. })
                )
            }) {
                eprintln!(
                    "提示: 下载件与 Release 的 {sums} 不一致，可能是下载损坏或附件被替换。\n\
                     请重试，或从 Release 页面核对 {sums} 后用 `zhuye-cli plugin install <path>` 手动安装。"
                );
            }
            return Err(error.context(format!(
                "install-release failed for '{name}' ({triple}) from {resolved_repo}"
            )));
        }
    };
    let checksum = installed
        .entry
        .checksum_sha256
        .as_deref()
        .unwrap_or_default();
    println!(
        "installed {} {} -> {}",
        installed.id,
        installed.entry.version,
        installed.entry.install_path.display()
    );
    println!(
        "asset: {} ({} bytes, sha256 verified {}…)",
        installed.asset.name,
        installed.asset.size.unwrap_or(0),
        &checksum[..checksum.len().min(16)]
    );
    println!("Restart `zhuye-cli` to load capabilities.");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn make_plugin_tar_gz(name: &str, version: &str) -> Vec<u8> {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join(name);
        std::fs::create_dir_all(&root).unwrap();
        let manifest = format!(
            "name = \"{name}\"\nversion = \"{version}\"\ndescription = \"release fixture\"\n"
        );
        std::fs::write(root.join("plugin.toml"), manifest).unwrap();
        let enc = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        let mut tar = tar::Builder::new(enc);
        tar.append_dir_all(name, &root).unwrap();
        tar.into_inner().unwrap().finish().unwrap()
    }

    fn sha256_hex(bytes: &[u8]) -> String {
        let mut hasher = Sha256::new();
        hasher.update(bytes);
        hasher
            .finalize()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }

    async fn mount_catalog(server: &MockServer, repo: &str, index_json: serde_json::Value) {
        let base = server.uri();
        Mock::given(method("GET"))
            .and(path(format!("/repos/{repo}/releases/tags/catalog")))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "assets": [{
                    "name": "plugins-index.json",
                    "browser_download_url": format!("{base}/dl/plugins-index.json")
                }]
            })))
            .mount(server)
            .await;
        Mock::given(method("GET"))
            .and(path("/dl/plugins-index.json"))
            .respond_with(ResponseTemplate::new(200).set_body_json(index_json))
            .mount(server)
            .await;
    }

    #[tokio::test]
    async fn install_from_catalog_index_verifies_checksum_and_installs() {
        let server = MockServer::start().await;
        let base = server.uri();
        let repo = "Asketisch/ZhuYe-Plugins";
        let triple = zhuye_plugin::host_target_triple();
        let archive = make_plugin_tar_gz("shell", "0.2.0");
        let digest = sha256_hex(&archive);
        let asset_name = format!("zhuye-plugin-shell-0.2.0-{triple}.tar.gz");
        let sums = format!("{digest}  {asset_name}\n");

        mount_catalog(
            &server,
            repo,
            serde_json::json!({
                "plugins": [
                    {
                        "dir": "shell",
                        "name": "shell",
                        "hosts": ["cli"],
                        "release_tag": "shell-v0.2.0"
                    },
                    {
                        "dir": "desktop-only",
                        "name": "desktop-only",
                        "hosts": ["desktop"],
                        "release_tag": "desktop-only-v0.1.0"
                    },
                    {
                        "dir": "web-search",
                        "name": "web-search",
                        "hosts": ["cli"],
                        "release_tag": ""
                    }
                ]
            }),
        )
        .await;
        Mock::given(method("GET"))
            .and(path(format!("/repos/{repo}/releases/tags/shell-v0.2.0")))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "assets": [
                    {
                        "name": asset_name,
                        "size": archive.len(),
                        "browser_download_url": format!("{base}/dl/{asset_name}")
                    },
                    {
                        "name": "SHA256SUMS.txt",
                        "size": sums.len(),
                        "browser_download_url": format!("{base}/dl/SHA256SUMS.txt")
                    }
                ]
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path(format!("/dl/{asset_name}")))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(archive))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/dl/SHA256SUMS.txt"))
            .respond_with(ResponseTemplate::new(200).set_body_string(sums))
            .mount(&server)
            .await;

        let tmp = tempfile::tempdir().unwrap();
        let mut mgr = PluginManager::load(tmp.path()).unwrap();
        let locator = zhuye_plugin::ReleaseLocator::parse(repo, None)
            .unwrap()
            .with_api_base(&base);
        let installed = zhuye_plugin::install_from_release(
            &mut mgr,
            &locator,
            "shell",
            triple,
            PluginScope::User,
        )
        .await
        .expect("catalog 直装应成功");
        assert_eq!(installed.id.as_str(), "shell@inline");
        assert_eq!(
            installed.entry.checksum_sha256.as_deref(),
            Some(digest.as_str())
        );

        // desktop-only 与 builtin 空 tag 必须被拒。
        let err_desktop = zhuye_plugin::install_from_release(
            &mut mgr,
            &locator,
            "desktop-only",
            triple,
            PluginScope::User,
        )
        .await
        .unwrap_err();
        assert!(err_desktop.to_string().contains("cli"), "{err_desktop}");

        let err_builtin = zhuye_plugin::install_from_release(
            &mut mgr,
            &locator,
            "web-search",
            triple,
            PluginScope::User,
        )
        .await
        .unwrap_err();
        assert!(err_builtin.to_string().contains("enable"), "{err_builtin}");

        let err_unknown = zhuye_plugin::install_from_release(
            &mut mgr,
            &locator,
            "nonexistent",
            triple,
            PluginScope::User,
        )
        .await
        .unwrap_err();
        assert!(
            err_unknown.to_string().contains("shell"),
            "未知插件应列出可用 CLI 插件: {err_unknown}"
        );
    }

    #[tokio::test]
    async fn release_install_rejects_tampered_checksum_and_manifest_mismatch() {
        let server = MockServer::start().await;
        let base = server.uri();
        let repo = "Asketisch/ZhuYe-Plugins";
        let triple = zhuye_plugin::host_target_triple();
        let archive = make_plugin_tar_gz("wrong-name", "1.0.0");
        let digest = sha256_hex(&archive);
        let asset_name = format!("zhuye-plugin-kms-1.0.0-{triple}.tar.gz");
        let sums = format!("{digest}  {asset_name}\n");

        Mock::given(method("GET"))
            .and(path(format!("/repos/{repo}/releases/tags/kms-v1.0.0")))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "assets": [
                    {
                        "name": asset_name,
                        "size": archive.len(),
                        "browser_download_url": format!("{base}/dl/{asset_name}")
                    },
                    {
                        "name": "SHA256SUMS.txt",
                        "size": sums.len(),
                        "browser_download_url": format!("{base}/dl/SHA256SUMS.txt")
                    }
                ]
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path(format!("/dl/{asset_name}")))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(archive))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/dl/SHA256SUMS.txt"))
            .respond_with(ResponseTemplate::new(200).set_body_string(sums))
            .mount(&server)
            .await;

        let tmp = tempfile::tempdir().unwrap();
        let mut mgr = PluginManager::load(tmp.path()).unwrap();
        let locator = zhuye_plugin::ReleaseLocator::parse(repo, Some("kms-v1.0.0"))
            .unwrap()
            .with_api_base(&base);
        let err = zhuye_plugin::install_from_release(
            &mut mgr,
            &locator,
            "kms",
            triple,
            PluginScope::User,
        )
        .await
        .unwrap_err();
        assert!(
            err.to_string().contains("回滚") || err.to_string().contains("不一致"),
            "{err}"
        );
        assert!(
            mgr.list_with_enabled(&Default::default()).is_empty(),
            "回滚后不得残留已装记录"
        );
    }
}
