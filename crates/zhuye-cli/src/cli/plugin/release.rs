//! `plugin install <name>` —— 按本机平台从 GitHub Release 下载独立插件归档并直装。
//!
//! 数据源与命名规范全部来自 submodule 的插件目录 SSOT(`plugins/catalog.toml`,
//! 编译期内嵌,指针升级后随重编译自动更新):
//! - 仅 `kind = "binary-release"` 的插件可走此路径(kms / shell / git-tools /
//!   computer-use / memory-distill);`gated` / `runtime-plugin` / `example` /
//!   `binary-local` 不随 Release 发布资产,裸名安装会被拒并列出可用名单。
//!   `binary-local` 一侧(如 `browser` / `code-search`,后者自指针 `b8b12892`
//!   起登记进 catalog)只能按目录 / 归档安装,上游 `scripts/package_plugin.sh`
//!   不为它们产出 Release 资产 —— 判定只看 `kind`,不猜目录名。
//! - 资产命名(上游 `scripts/package_plugin.sh`):
//!   `zhuye-plugin-<name>-<version>-<target-triple>.tar.gz`;Windows 目标另有
//!   `.zip` 但引擎拒绝 zip,本路径恒取 `.tar.gz`。
//! - release 端点由 catalog 的 `release_tag` 决定:`latest` →
//!   `https://api.github.com/repos/<repo>/releases/latest`(上游独立插件发布
//!   `make_latest: false`,不抢占 `releases/latest`,主 `v*` Release 携带全部
//!   插件资产),热修 tag → `/releases/tags/<tag>`。
//! - 校验和载体随发布流水线而异(指针 e10ad34e 对真实 v0.1.23 Release 实测):
//!   **主 `v*` Release**(`release.yml`)把逐资产 `.sha256` 合并为一份
//!   `SHA256SUMS.txt`(`sha256sum` 格式)后 `rm -f *.sha256`,附件里**没有**
//!   逐资产 sidecar;**独立插件 Release**(`plugin-<name>-v*`)才随资产上传
//!   逐个 `.sha256`。故聚合清单优先、sidecar 回退,两者皆无即 fail-closed。
//!
//! 链路:解析 catalog → 查 release assets → 按本机 target triple 挑资产 →
//! 取期望校验和(聚合清单 / sidecar,缺失即止)→ 有界流式下载 → sha256
//! 校验(fail-closed)→ 交给引擎 `PluginManager::install_local` 归档直装
//! (防 zip-slip / 拒绝软硬链接 / 恢复 `bin/` 可执行位,行为锚点 C22)。
//!
//! 环境变量:
//! - `ZHUYE_PLUGIN_RELEASE_API`:整体覆盖 release 清单端点(离线测试注入本地
//!   mock server);
//! - `ZHUYE_GITHUB_TOKEN`:可选 Bearer,提升 GitHub API 匿名配额。

use std::io::Write;
use std::path::Path;
use std::sync::OnceLock;
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use serde::Deserialize;
use sha2::{Digest, Sha256};

use zhuye_plugin::state::PluginScope;
use zhuye_plugin::{MarketplaceName, PluginManager};

use super::scope_label;

/// submodule 的插件目录 SSOT(编译期内嵌;不在 submodule 内改动,升级指针即跟随)。
const CATALOG_TOML: &str = include_str!("../../../../../zhuye-agent/plugins/catalog.toml");

/// 单个归档(压缩包本体)下载上限 256 MiB。引擎解包层的口径是单条目上限
/// `manager/fs_util.rs::MAX_ARCHIVE_FILE_BYTES`(256 MiB)+ 解包总量上限
/// `MAX_ARCHIVE_TOTAL_BYTES`(1 GiB);这里对压缩归档先断流,防异常资产拖垮
/// 磁盘(单平台包远小于此,v0.1.23 实测最大约 5.5 MiB)。
const MAX_ARCHIVE_BYTES: usize = 256 * 1024 * 1024;
/// release 清单 JSON 上限(GitHub release 响应远小于此,防异常响应)。
const MAX_RELEASE_JSON_BYTES: usize = 4 * 1024 * 1024;
/// `.sha256` sidecar 上限(64 位十六进制 + 文件名,4 KiB 足矣)。
const MAX_CHECKSUM_BYTES: usize = 4 * 1024;
/// 主 Release 聚合校验清单的资产名(上游 `release.yml` 合并逐资产 `.sha256`
/// 后的统一附件;v0.1.23 实测 44 行约 5 KiB)。
const SUMS_MANIFEST_ASSET: &str = "SHA256SUMS.txt";
/// 聚合校验清单上限(每行约 100 字节,1 MiB 可容纳上万个资产)。
const MAX_SUMS_MANIFEST_BYTES: usize = 1024 * 1024;

/// catalog 中一个可独立分发的插件(`kind = "binary-release"`)。
#[derive(Debug, Clone)]
pub(crate) struct ReleasePlugin {
    /// 插件目录名(= 资产名中的 `<name>` 段)。
    pub name: String,
    /// 发布平台矩阵(target triple 列表,来自 catalog `targets`)。
    pub targets: Vec<String>,
    /// 发布 tag:`latest` 或热修时的具体独立 tag。
    pub release_tag: String,
}

/// catalog.toml 的反序列化骨架(只取需要的字段)。
#[derive(Deserialize)]
struct CatalogToml {
    #[serde(default)]
    repo: Option<RepoSection>,
    #[serde(default)]
    plugins: Vec<CatalogPlugin>,
}

#[derive(Deserialize)]
struct RepoSection {
    github: String,
}

#[derive(Deserialize)]
struct CatalogPlugin {
    dir: String,
    kind: String,
    #[serde(default)]
    release_tag: Option<String>,
    #[serde(default)]
    targets: Vec<String>,
}

/// 解析内嵌 catalog:返回 `owner/repo` 段与 binary-release 插件清单。
fn parse_catalog() -> Result<(String, Vec<ReleasePlugin>)> {
    let parsed: CatalogToml =
        toml::from_str(CATALOG_TOML).context("解析插件目录 catalog.toml 失败")?;
    let repo = parsed
        .repo
        .map(|r| r.github)
        .ok_or_else(|| anyhow!("catalog.toml 缺少 [repo] 段"))?;
    let plugins = parsed
        .plugins
        .into_iter()
        .filter(|p| p.kind == "binary-release")
        .map(|p| ReleasePlugin {
            name: p.dir,
            targets: p.targets,
            release_tag: p.release_tag.unwrap_or_else(|| "latest".to_string()),
        })
        .collect();
    Ok((repo, plugins))
}

/// 当前宿主的 target triple。
///
/// **镜像 submodule `zhuye-plugin/src/capabilities/mod.rs::host_target_triple`**
/// (submodule 只读,故在本仓复制;两侧口径必须与 catalog `targets` / 发布矩阵
/// 同步,改这里前先对照引擎侧)。
fn host_target_triple() -> &'static str {
    if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        "aarch64-apple-darwin"
    } else if cfg!(all(target_os = "macos", target_arch = "x86_64")) {
        "x86_64-apple-darwin"
    } else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        "x86_64-unknown-linux-gnu"
    } else if cfg!(all(target_os = "linux", target_arch = "aarch64")) {
        "aarch64-unknown-linux-gnu"
    } else if cfg!(all(target_os = "windows", target_arch = "x86_64")) {
        "x86_64-pc-windows-msvc"
    } else if cfg!(all(target_os = "windows", target_arch = "aarch64")) {
        "aarch64-pc-windows-msvc"
    } else {
        std::env::consts::ARCH
    }
}

/// release 清单端点(纯函数):`latest` → `/releases/latest`,热修 tag →
/// `/releases/tags/<tag>`(与上游 catalog `release_tag` 语义一致)。
fn release_api_url_for(repo: &str, tag: &str) -> String {
    if tag == "latest" {
        format!("https://api.github.com/repos/{repo}/releases/latest")
    } else {
        format!("https://api.github.com/repos/{repo}/releases/tags/{tag}")
    }
}

/// release 清单端点(入口用):env `ZHUYE_PLUGIN_RELEASE_API` 整体覆盖,供
/// 离线测试注入本地 mock server。
fn release_api_url(repo: &str, tag: &str) -> String {
    if let Ok(url) = std::env::var("ZHUYE_PLUGIN_RELEASE_API")
        && !url.trim().is_empty()
    {
        return url.trim().to_string();
    }
    release_api_url_for(repo, tag)
}

/// 从 release assets 里挑出 `<name>` 的本机 `.tar.gz` 资产,返回 (资产名, 版本)。
///
/// 命名规范(上游 `scripts/package_plugin.sh`):`zhuye-plugin-<name>-<version>-<triple>.tar.gz`。
/// 同一 release 内通常只有单一版本,按清单顺序取第一个命中。
fn pick_asset(assets: &[String], plugin: &str, triple: &str) -> Option<(String, String)> {
    let prefix = format!("zhuye-plugin-{plugin}-");
    let suffix = format!("-{triple}.tar.gz");
    assets.iter().find_map(|asset| {
        let stem = asset.strip_suffix(&suffix)?;
        let version = stem.strip_prefix(&prefix)?;
        if version.is_empty() || version.contains('/') {
            return None;
        }
        Some((asset.clone(), version.to_string()))
    })
}

/// 从 `sha256sum` 格式的聚合校验清单里取 `asset_name` 的 sha256(小写十六进制)。
///
/// 主 Release 的 `SHA256SUMS.txt` 行格式为 `<hex>␠␠<文件名>`(文本模式两个
/// 空格;二进制模式为 `␠*<文件名>`),按**完整文件名**精确匹配 —— 同名
/// `.tar.gz` 与 `.zip` 是不同条目,不得互相命中。与本资产无关的行原样跳过;
/// 但本资产的哈希不是 64 位十六进制、或同一资产出现多条且哈希不一致
/// (清单自相矛盾)时返回 `None`,由调用方 fail-closed。
fn checksum_from_sums_manifest(sums: &str, asset_name: &str) -> Option<String> {
    let mut matched: Option<String> = None;
    for line in sums.lines() {
        // 行尾 `\r\n` 兼容;切不出「哈希 文件名」的行与本资产无关,跳过。
        let Some((digest, name)) = line.trim_end_matches('\r').split_once(' ') else {
            continue;
        };
        let name = name.trim_start_matches([' ', '*']);
        if name != asset_name {
            continue;
        }
        let digest = digest.to_ascii_lowercase();
        if digest.len() != 64 || !digest.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        match &matched {
            // 同一资产两条哈希不一致 = 清单不可信,宁可拒装。
            Some(prev) if *prev != digest => return None,
            Some(_) => {}
            None => matched = Some(digest),
        }
    }
    matched
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct AllowedMockOrigin {
    scheme: String,
    host: Option<String>,
    port: Option<u16>,
}

impl AllowedMockOrigin {
    fn from_override(api_override: Option<&str>) -> Option<Self> {
        let parsed = reqwest::Url::parse(api_override?).ok()?;
        Some(Self {
            scheme: parsed.scheme().to_string(),
            host: parsed.host_str().map(str::to_ascii_lowercase),
            port: parsed.port_or_known_default(),
        })
    }

    fn matches(&self, parsed: &reqwest::Url) -> bool {
        self.scheme == parsed.scheme()
            && self.host.as_deref() == parsed.host_str().map(|h| h.to_ascii_lowercase()).as_deref()
            && self.port == parsed.port_or_known_default()
    }
}

fn should_attach_github_token(parsed: &reqwest::Url) -> bool {
    parsed.scheme() == "https"
        && matches!(parsed.host_str(), Some(h) if h.eq_ignore_ascii_case("api.github.com") || h.eq_ignore_ascii_case("github.com"))
}

fn validate_release_url(
    url_str: &str,
    mock_origin: Option<&AllowedMockOrigin>,
) -> Result<reqwest::Url> {
    let parsed =
        reqwest::Url::parse(url_str).with_context(|| format!("非法 Release URL: {url_str}"))?;
    if parsed.scheme() == "https" {
        return Ok(parsed);
    }
    if let Some(origin) = mock_origin
        && (origin.scheme == "http" || origin.scheme == "https")
        && origin.matches(&parsed)
    {
        return Ok(parsed);
    }
    bail!("拒绝非 HTTPS Release 请求: {url_str}")
}

/// 进程级复用的 HTTP 客户端：TLS 连接池复用 + 拒绝 `https -> http` 重定向降级 + 限制跳数。
fn github_client() -> Result<&'static reqwest::Client> {
    static CLIENT: OnceLock<Result<reqwest::Client, String>> = OnceLock::new();
    let res = CLIENT.get_or_init(|| {
        let redirect = reqwest::redirect::Policy::custom(|attempt| {
            if attempt.previous().len() >= 10 {
                return attempt.error("too many redirects");
            }
            if attempt.previous().iter().any(|u| u.scheme() == "https")
                && attempt.url().scheme() != "https"
            {
                return attempt.error("refusing https to non-https redirect downgrade");
            }
            attempt.follow()
        });
        reqwest::Client::builder()
            .timeout(Duration::from_secs(60))
            .redirect(redirect)
            .build()
            .map_err(|e| format!("构建 reqwest client 失败: {e}"))
    });
    match res {
        Ok(client) => Ok(client),
        Err(msg) => bail!("{msg}"),
    }
}

/// 有界流式下载到内存(release 清单 JSON / 聚合校验清单 / sha256 sidecar 用)。
async fn fetch_bounded(
    url: &str,
    max: usize,
    mock_origin: Option<&AllowedMockOrigin>,
) -> Result<Vec<u8>> {
    let parsed = validate_release_url(url, mock_origin)?;
    let client = github_client()?;
    let mut builder = client
        .get(parsed.clone())
        .header("User-Agent", "zhuye-cli-plugin-install");
    if should_attach_github_token(&parsed)
        && let Ok(token) = std::env::var("ZHUYE_GITHUB_TOKEN")
        && !token.trim().is_empty()
    {
        builder = builder.bearer_auth(token.trim());
    }
    let mut resp = builder
        .send()
        .await
        .with_context(|| format!("GET {url} 失败"))?;
    if !resp.status().is_success() {
        bail!("GET {url} 返回 {}", resp.status());
    }
    let mut bytes: Vec<u8> = Vec::new();
    while let Some(chunk) = resp
        .chunk()
        .await
        .with_context(|| format!("读 {url} 响应失败"))?
    {
        let next_len = bytes
            .len()
            .checked_add(chunk.len())
            .ok_or_else(|| anyhow!("GET {url} 响应长度溢出"))?;
        if next_len > max {
            bail!("GET {url} 响应超过 {max} 字节上限,已断流");
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

/// 解析 `asset_name` 的期望 sha256(小写十六进制)。
async fn expected_checksum(
    assets: &[(String, String)],
    asset_name: &str,
    asset_url: &str,
    mock_origin: Option<&AllowedMockOrigin>,
) -> Result<String> {
    if let Some(sums_url) = assets
        .iter()
        .find(|(name, _)| name.as_str() == SUMS_MANIFEST_ASSET)
        .map(|(_, url)| url.as_str())
    {
        let body = fetch_bounded(sums_url, MAX_SUMS_MANIFEST_BYTES, mock_origin)
            .await
            .with_context(|| format!("下载聚合校验清单 {SUMS_MANIFEST_ASSET} 失败"))?;
        return checksum_from_sums_manifest(&String::from_utf8_lossy(&body), asset_name)
            .ok_or_else(|| {
                anyhow!(
                    "{SUMS_MANIFEST_ASSET} 里没有 {asset_name} 的有效 sha256\
                     (条目缺失、损坏或自相矛盾),拒绝安装"
                )
            });
    }
    let checksum_url = format!("{asset_url}.sha256");
    let sidecar = fetch_bounded(&checksum_url, MAX_CHECKSUM_BYTES, mock_origin)
        .await
        .with_context(|| {
            format!(
                "下载校验和 {checksum_url} 失败(release 既无 {SUMS_MANIFEST_ASSET} \
                 也无逐资产 .sha256 sidecar)"
            )
        })?;
    Ok(String::from_utf8_lossy(&sidecar)
        .split_whitespace()
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase())
}

/// 有界单遍流式下载并同步计算 SHA-256（避免落盘后二次全盘扫描并消除 TOCTOU）。
async fn download_to_file_with_sha256(
    url: &str,
    dest: &Path,
    max: u64,
    mock_origin: Option<&AllowedMockOrigin>,
) -> Result<(u64, String)> {
    let parsed = validate_release_url(url, mock_origin)?;
    let client = github_client()?;
    let mut builder = client
        .get(parsed.clone())
        .header("User-Agent", "zhuye-cli-plugin-install");
    if should_attach_github_token(&parsed)
        && let Ok(token) = std::env::var("ZHUYE_GITHUB_TOKEN")
        && !token.trim().is_empty()
    {
        builder = builder.bearer_auth(token.trim());
    }
    let mut resp = builder
        .send()
        .await
        .with_context(|| format!("GET {url} 失败"))?;
    if !resp.status().is_success() {
        bail!("GET {url} 返回 {}", resp.status());
    }
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        // unix 下收紧权限(归档内容在写入完成前不可被其他用户读)。
        use std::os::unix::fs::OpenOptionsExt as _;
        opts.mode(0o600);
    }
    let mut file = opts
        .open(dest)
        .with_context(|| format!("创建临时文件 {} 失败", dest.display()))?;
    let mut total: u64 = 0;
    let mut hasher = Sha256::new();
    while let Some(chunk) = resp
        .chunk()
        .await
        .with_context(|| format!("读 {url} 响应失败"))?
    {
        total = total
            .checked_add(chunk.len() as u64)
            .ok_or_else(|| anyhow!("GET {url} 响应长度溢出"))?;
        if total > max {
            let _ = file.sync_all();
            drop(file);
            let _ = std::fs::remove_file(dest);
            bail!("GET {url} 超过 {max} 字节上限,已断流");
        }
        hasher.update(&chunk);
        file.write_all(&chunk)
            .with_context(|| format!("写出 {} 失败", dest.display()))?;
    }
    file.sync_all().ok();
    let digest = hasher.finalize();
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    Ok((total, hex))
}

/// 裸名安装入口:读默认 plugins root 并透传 release API env 覆盖。
pub async fn install_from_release(name: &str, scope: PluginScope) -> Result<()> {
    let root = zhuye_plugin::default_plugins_root()
        .ok_or_else(|| anyhow!("HOME unset; cannot locate plugins dir"))?;
    let api_override = std::env::var("ZHUYE_PLUGIN_RELEASE_API")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    install_from_release_with(name, scope, &root, api_override.as_deref()).await
}

/// 实际安装链路(`plugins_root` / `api_override` 参数化,便于单测隔离 HOME 与网络)。
pub(crate) async fn install_from_release_with(
    name: &str,
    scope: PluginScope,
    plugins_root: &Path,
    api_override: Option<&str>,
) -> Result<()> {
    let (repo, plugins) = parse_catalog()?;
    let entry = plugins.iter().find(|p| p.name == name).ok_or_else(|| {
        let available = plugins
            .iter()
            .map(|p| p.name.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        anyhow!(
            "'{name}' 不是随 Release 独立分发的插件(内置门控 / 运行时插件 / 本地构建插件请用目录安装)。可用: {available}"
        )
    })?;

    let triple = host_target_triple();
    if !entry.targets.iter().any(|t| t == triple) {
        bail!(
            "插件 {name} 没有适配 {triple} 的发布资产;支持平台: {}",
            entry.targets.join(" ")
        );
    }

    let mock_origin = AllowedMockOrigin::from_override(api_override);
    let api_url = api_override
        .map(str::to_string)
        .unwrap_or_else(|| release_api_url_for(&repo, &entry.release_tag));
    println!("⬇ 正在查询 {name} 的发布清单({api_url})…");
    let body = fetch_bounded(&api_url, MAX_RELEASE_JSON_BYTES, mock_origin.as_ref()).await?;
    let release: serde_json::Value =
        serde_json::from_slice(&body).with_context(|| format!("解析 {api_url} 响应失败"))?;
    let assets: Vec<(String, String)> = release["assets"]
        .as_array()
        .map(|list| {
            list.iter()
                .filter_map(|a| {
                    let n = a["name"].as_str()?.to_string();
                    let u = a["browser_download_url"].as_str()?.to_string();
                    Some((n, u))
                })
                .collect()
        })
        .unwrap_or_default();

    let asset_names: Vec<String> = assets.iter().map(|(n, _)| n.clone()).collect();
    let (asset_name, _version) = pick_asset(&asset_names, name, triple).ok_or_else(|| {
        // 列出当前 release 实际提供的归档(不限插件),方便判断是平台矩阵缺口
        // 还是 tag / 资产错位。
        let mut offered: Vec<String> = asset_names
            .iter()
            .filter_map(|n| n.strip_suffix(".tar.gz").map(str::to_string))
            .collect();
        offered.sort();
        offered.dedup();
        anyhow!(
            "当前 release 没有适配 {triple} 的资产(zhuye-plugin-{name}-<version>-{triple}.tar.gz);该 release 已提供的归档: {}",
            if offered.is_empty() { "无".to_string() } else { offered.join(" ") }
        )
    })?;
    let asset_url = assets
        .iter()
        .find(|(n, _)| *n == asset_name)
        .map(|(_, u)| u.clone())
        .ok_or_else(|| anyhow!("资产 {asset_name} 缺少下载地址"))?;

    // 期望校验和先于归档解析(fail-closed):release 没有任何校验载体、或
    // 聚合清单里查不到该资产时,在下载归档之前就拒绝,不浪费流量。
    let expected =
        expected_checksum(&assets, &asset_name, &asset_url, mock_origin.as_ref()).await?;

    // 归档落临时目录(文件名保留 .tar.gz 后缀 —— 引擎 install_local
    // 按扩展名识别归档;staging 存活到安装完成)。
    let staging = tempfile::tempdir().context("创建临时目录失败")?;
    let archive_path = staging.path().join(&asset_name);
    println!("⬇ {asset_name} …");
    let (_bytes, actual) = download_to_file_with_sha256(
        &asset_url,
        &archive_path,
        MAX_ARCHIVE_BYTES as u64,
        mock_origin.as_ref(),
    )
    .await?;

    // sha256 校验(fail-closed):期望值来自主 Release 聚合清单或独立插件
    // Release 的逐资产 sidecar,与实际值不一致即拒装。
    if expected.len() != 64 || expected != actual {
        bail!("sha256 校验失败:期望 {expected} 实际 {actual}({asset_name} 可能被篡改或传输损坏)");
    }
    println!("✓ sha256 校验通过({actual})");

    // 交给引擎归档直装(防 zip-slip / 拒绝软硬链接 / 恢复 bin 可执行位)。
    let mut mgr = PluginManager::load(plugins_root)?;
    let (id, installed) = mgr
        .install_local(&archive_path, &MarketplaceName::inline(), scope)
        .with_context(|| format!("安装归档 {} 失败", archive_path.display()))?;
    println!(
        "installed {} (v{}, scope={}) -> {}",
        id,
        installed.version,
        scope_label(installed.scope),
        installed.install_path.display()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_lists_binary_release_plugins_only() {
        let (repo, plugins) = parse_catalog().expect("catalog 应可解析");
        assert_eq!(repo, "Asketisch/ZhuYe", "[repo].github 应指向发布仓库");
        let names: Vec<&str> = plugins.iter().map(|p| p.name.as_str()).collect();
        for expected in [
            "kms",
            "shell",
            "git-tools",
            "computer-use",
            "memory-distill",
        ] {
            assert!(
                names.contains(&expected),
                "catalog 缺少 {expected}: {names:?}"
            );
        }
        // 非分发型不得混入:browser / code-search 本地构建 / plugin-demo 示例 /
        // gated 门控 / runtime-plugin。code-search 自指针 b8b12892 起登记进
        // catalog(`kind = "binary-local"`),必须与 browser 同口径被裸名拒绝。
        for excluded in [
            "browser",
            "code-search",
            "plugin-demo",
            "web-search",
            "notebook",
            "model-routing",
            "background-watch",
        ] {
            assert!(
                !names.contains(&excluded),
                "{excluded} 不应进入发布名单: {names:?}"
            );
        }
        // memory-distill 是 5 平台矩阵(Windows ARM64 暂缓),其余 6 平台;release_tag 默认 latest。
        let md = plugins.iter().find(|p| p.name == "memory-distill").unwrap();
        assert_eq!(
            md.targets.len(),
            5,
            "memory-distill 平台矩阵: {:?}",
            md.targets
        );
        assert!(!md.targets.iter().any(|t| t == "aarch64-pc-windows-msvc"));
        let kms = plugins.iter().find(|p| p.name == "kms").unwrap();
        assert_eq!(kms.targets.len(), 6);
        assert_eq!(kms.release_tag, "latest");
    }

    #[test]
    fn host_target_triple_falls_inside_catalog_matrix() {
        let triple = host_target_triple();
        let (_, plugins) = parse_catalog().unwrap();
        assert!(
            plugins
                .iter()
                .any(|p| p.targets.iter().any(|t| t == triple)),
            "本机 triple {triple} 应落在至少一个发布插件的平台矩阵内"
        );
    }

    #[test]
    fn pick_asset_matches_exact_prefix_suffix_and_extracts_version() {
        let assets = vec![
            "zhuye-plugin-kms-0.1.0-aarch64-apple-darwin.tar.gz".to_string(),
            "zhuye-plugin-kms-0.1.0-aarch64-apple-darwin.tar.gz.sha256".to_string(),
            "zhuye-plugin-kms-0.1.0-x86_64-pc-windows-msvc.zip".to_string(),
            "zhuye-plugin-shell-0.1.0-aarch64-apple-darwin.tar.gz".to_string(),
            "zhuye-plugin-kms-other-aarch64-apple-darwin.tar.gz".to_string(),
        ];
        let (name, version) = pick_asset(&assets, "kms", "aarch64-apple-darwin").expect("应命中");
        assert_eq!(name, "zhuye-plugin-kms-0.1.0-aarch64-apple-darwin.tar.gz");
        assert_eq!(version, "0.1.0");
        // sidecar / zip / 他插件 / 他平台不得命中。
        assert!(pick_asset(&assets, "kms", "x86_64-unknown-linux-gnu").is_none());
        assert!(pick_asset(&assets, "shell", "x86_64-pc-windows-msvc").is_none());
        assert!(pick_asset(&assets, "git-tools", "aarch64-apple-darwin").is_none());
        // 版本段为空(形如 zhuye-plugin-kms--<triple>.tar.gz)不得命中。
        let degenerate = vec!["zhuye-plugin-kms--aarch64-apple-darwin.tar.gz".to_string()];
        assert!(pick_asset(&degenerate, "kms", "aarch64-apple-darwin").is_none());
    }

    #[test]
    fn release_api_url_respects_release_tag() {
        assert_eq!(
            release_api_url_for("Asketisch/ZhuYe", "latest"),
            "https://api.github.com/repos/Asketisch/ZhuYe/releases/latest"
        );
        assert_eq!(
            release_api_url_for("Asketisch/ZhuYe", "plugin-kms-v0.1.1"),
            "https://api.github.com/repos/Asketisch/ZhuYe/releases/tags/plugin-kms-v0.1.1"
        );
    }

    #[test]
    fn bare_name_outside_catalog_is_rejected_with_available_list() {
        // install_from_release_with 的第一步是 catalog 校验,这里直接验证错误口径。
        let err = tokio_block_on(install_from_release_with(
            "web-search",
            PluginScope::User,
            Path::new("/nonexistent-plugins-root"),
            None,
        ))
        .expect_err("非分发型插件必须被拒");
        let msg = format!("{err:#}");
        assert!(msg.contains("web-search"), "错误应回显插件名: {msg}");
        assert!(msg.contains("kms"), "错误应列出可用插件: {msg}");
        assert!(msg.contains("memory-distill"), "错误应列出可用插件: {msg}");
    }

    /// `block_on` 小包装:dev-deps tokio 已带 rt;不与 bootstrap 的
    /// current_thread 约束相关(测试内独立 runtime)。
    fn tokio_block_on<F: std::future::Future>(fut: F) -> F::Output {
        tokio::runtime::Runtime::new().unwrap().block_on(fut)
    }

    // ── wiremock 全链路:mock release API + 资产 + 校验载体,断言真装到 plugins_root ──

    /// 现场构造最小插件目录(name/version 的 plugin.toml)并按上游资产布局
    /// 打 tar.gz(顶层包一层目录,归档内定位唯一插件根)。
    fn make_plugin_tar_gz(name: &str) -> Vec<u8> {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join(name);
        std::fs::create_dir_all(&root).unwrap();
        let manifest = format!(
            "name = \"{name}\"\nversion = \"9.9.9\"\ndescription = \"release-install fixture\"\n"
        );
        std::fs::write(root.join("plugin.toml"), manifest).unwrap();
        let enc = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        let mut tar = tar::Builder::new(enc);
        tar.append_dir_all(name, &root).unwrap();
        tar.into_inner().unwrap().finish().unwrap()
    }

    fn sha256_hex_of(bytes: &[u8]) -> String {
        let mut hasher = Sha256::new();
        hasher.update(bytes);
        hasher
            .finalize()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }

    /// 聚合校验清单正文(`sha256sum` 文本模式:哈希与文件名两空格分隔)。
    fn sums_manifest(entries: &[(&str, &str)]) -> String {
        entries
            .iter()
            .map(|(name, digest)| format!("{digest}  {name}\n"))
            .collect()
    }

    /// mock 资产的固定名(与 `mount_*_release_server` 的清单一致)。
    fn mock_asset_name(plugin_name: &str) -> String {
        format!(
            "zhuye-plugin-{plugin_name}-9.9.9-{}.tar.gz",
            host_target_triple()
        )
    }

    /// 组一个 mock **独立插件 Release** server(`plugin-<name>-v*` 布局):
    /// 清单端点 + 资产端点 + 逐资产 `.sha256` sidecar 端点,无聚合清单。
    async fn mount_release_server(
        plugin_name: &str,
        archive_bytes: &[u8],
        checksum_text: &str,
    ) -> wiremock::MockServer {
        use wiremock::matchers::{method, path};
        let triple = host_target_triple();
        let asset = format!("zhuye-plugin-{plugin_name}-9.9.9-{triple}.tar.gz");
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(method("GET"))
            .and(path("/releases/latest"))
            .respond_with(
                wiremock::ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "tag_name": "v9.9.9",
                    "assets": [
                        {"name": asset, "browser_download_url": format!("{}/download/{asset}", server.uri())},
                        {"name": format!("{asset}.sha256"), "browser_download_url": format!("{}/download/{asset}.sha256", server.uri())},
                    ]
                })),
            )
            .mount(&server)
            .await;
        wiremock::Mock::given(method("GET"))
            .and(path(format!("/download/{asset}")))
            .respond_with(
                wiremock::ResponseTemplate::new(200).set_body_bytes(archive_bytes.to_vec()),
            )
            .mount(&server)
            .await;
        wiremock::Mock::given(method("GET"))
            .and(path(format!("/download/{asset}.sha256")))
            .respond_with(
                wiremock::ResponseTemplate::new(200).set_body_string(checksum_text.to_string()),
            )
            .mount(&server)
            .await;
        server
    }

    /// 组一个 mock **主 Release** server(`v*` 布局,镜像真实 v0.1.23):附件
    /// 只有归档 + 聚合 `SHA256SUMS.txt`,**没有**逐资产 sidecar 端点。
    async fn mount_main_release_server(
        plugin_name: &str,
        archive_bytes: &[u8],
        sums_text: &str,
    ) -> wiremock::MockServer {
        use wiremock::matchers::{method, path};
        let asset = mock_asset_name(plugin_name);
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(method("GET"))
            .and(path("/releases/latest"))
            .respond_with(
                wiremock::ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "tag_name": "v9.9.9",
                    "assets": [
                        {"name": asset, "browser_download_url": format!("{}/download/{asset}", server.uri())},
                        {"name": SUMS_MANIFEST_ASSET,
                         "browser_download_url": format!("{}/download/{SUMS_MANIFEST_ASSET}", server.uri())},
                    ]
                })),
            )
            .mount(&server)
            .await;
        wiremock::Mock::given(method("GET"))
            .and(path(format!("/download/{asset}")))
            .respond_with(
                wiremock::ResponseTemplate::new(200).set_body_bytes(archive_bytes.to_vec()),
            )
            .mount(&server)
            .await;
        wiremock::Mock::given(method("GET"))
            .and(path(format!("/download/{SUMS_MANIFEST_ASSET}")))
            .respond_with(
                wiremock::ResponseTemplate::new(200).set_body_string(sums_text.to_string()),
            )
            .mount(&server)
            .await;
        server
    }

    /// 独立插件 Release 布局(逐资产 sidecar、无聚合清单)→ sidecar 回退路径。
    #[tokio::test]
    async fn install_from_release_downloads_verifies_and_installs() {
        let plugin_name = "kms";
        let archive = make_plugin_tar_gz(plugin_name);
        let checksum = format!("{}  archive.tar.gz\n", sha256_hex_of(&archive));
        let server = mount_release_server(plugin_name, &archive, &checksum).await;

        let plugins_root = tempfile::tempdir().unwrap();
        install_from_release_with(
            plugin_name,
            PluginScope::User,
            plugins_root.path(),
            Some(&format!("{}/releases/latest", server.uri())),
        )
        .await
        .expect("全链路安装应成功");

        // 行为锚点:安装台账真实落盘 + 缓存副本出现 plugin.toml
        // (cache/<marketplace>/<plugin>/<version>/ 布局)。
        let state = std::fs::read_to_string(plugins_root.path().join("installed_plugins.json"))
            .expect("安装台账应落盘");
        assert!(state.contains("kms@inline"), "台账应含 kms@inline: {state}");
        let manifest = plugins_root
            .path()
            .join("cache/inline/kms/9.9.9/plugin.toml");
        assert!(manifest.is_file(), "缓存副本应存在: {}", manifest.display());

        // 同 (id, scope) 重复安装 → AlreadyInstalled 透传。
        let err = install_from_release_with(
            plugin_name,
            PluginScope::User,
            plugins_root.path(),
            Some(&format!("{}/releases/latest", server.uri())),
        )
        .await
        .expect_err("重复安装应报错");
        assert!(
            format!("{err:#}").contains("已安装"),
            "错误应含已装提示: {err:#}"
        );
    }

    /// 独立插件 Release 布局:sidecar 被篡改 → fail-closed 且不写台账。
    #[tokio::test]
    async fn install_from_release_fails_closed_on_checksum_mismatch() {
        let plugin_name = "shell";
        let archive = make_plugin_tar_gz(plugin_name);
        // 篡改 sidecar:前 8 位替换成 0,其余保持长度 64。
        let mut wrong = sha256_hex_of(&archive);
        wrong.replace_range(0..8, "00000000");
        let checksum = format!("{wrong}  archive.tar.gz\n");
        let server = mount_release_server(plugin_name, &archive, &checksum).await;

        let plugins_root = tempfile::tempdir().unwrap();
        let err = install_from_release_with(
            plugin_name,
            PluginScope::User,
            plugins_root.path(),
            Some(&format!("{}/releases/latest", server.uri())),
        )
        .await
        .expect_err("校验和不匹配必须 fail-closed");
        let msg = format!("{err:#}");
        assert!(msg.contains("sha256 校验失败"), "错误应指明校验失败: {msg}");
        // 带病资产不得留下半装状态。
        assert!(
            !plugins_root.path().join("installed_plugins.json").exists(),
            "校验失败不得写安装台账"
        );
    }

    #[tokio::test]
    async fn install_from_release_reports_missing_platform() {
        // assets 里只有 shell 的 mac 资产 → 请求 kms 报「没有适配 <本机 triple> 的资产」。
        let triple = host_target_triple();
        let server = wiremock::MockServer::start().await;
        use wiremock::matchers::{method, path};
        wiremock::Mock::given(method("GET"))
            .and(path("/releases/latest"))
            .respond_with(
                wiremock::ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "tag_name": "v9.9.9",
                    "assets": [
                        {"name": format!("zhuye-plugin-shell-9.9.9-{triple}.tar.gz"),
                         "browser_download_url": format!("{}/download/x", server.uri())},
                    ]
                })),
            )
            .mount(&server)
            .await;

        let plugins_root = tempfile::tempdir().unwrap();
        let err = install_from_release_with(
            "kms",
            PluginScope::User,
            plugins_root.path(),
            Some(&format!("{}/releases/latest", server.uri())),
        )
        .await
        .expect_err("平台不匹配应报错");
        let msg = format!("{err:#}");
        assert!(msg.contains("没有适配"), "错误应说明平台缺失: {msg}");
        assert!(msg.contains(triple), "错误应回显本机 triple: {msg}");
        assert!(msg.contains("shell"), "错误应列出已提供的平台: {msg}");
    }

    // ── 聚合校验清单(主 Release 布局)──
    //
    // 回归背景:真实 `v0.1.21` / `v0.1.23` 主 Release 的附件里**没有**逐资产
    // `.sha256`(`release.yml` 合并成一份 `SHA256SUMS.txt` 后 `rm -f *.sha256`),
    // 只认 sidecar 的实现对 `releases/latest` 恒 404,裸名安装在线上从未成功。

    const KMS_TGZ: &str = "zhuye-plugin-kms-0.1.0-aarch64-apple-darwin.tar.gz";

    #[test]
    fn checksum_from_sums_manifest_matches_exact_asset_name() {
        // 镜像真实行格式:`sha256sum` 文本模式两空格、可能大写的哈希、同名
        // sidecar / `.zip` 与他插件混排(按文件名排序后彼此相邻)。
        let sums = sums_manifest(&[
            ("zhuye-0.1.23-arm64-apple-darwin.dmg", &"a".repeat(64)),
            (KMS_TGZ, &"B".repeat(64)),
            (
                "zhuye-plugin-kms-0.1.0-aarch64-apple-darwin.tar.gz.sha256",
                &"c".repeat(64),
            ),
            (
                "zhuye-plugin-kms-0.1.0-aarch64-apple-darwin.zip",
                &"d".repeat(64),
            ),
            (
                "zhuye-plugin-shell-0.1.0-aarch64-apple-darwin.tar.gz",
                &"e".repeat(64),
            ),
        ]);
        // 命中并归一为小写。
        assert_eq!(
            checksum_from_sums_manifest(&sums, KMS_TGZ).as_deref(),
            Some("b".repeat(64).as_str())
        );
        // 同名 `.zip` 是独立条目(真实资产名不含 `.tar.gz`),各查各的哈希。
        const KMS_ZIP: &str = "zhuye-plugin-kms-0.1.0-aarch64-apple-darwin.zip";
        assert_eq!(
            checksum_from_sums_manifest(&sums, KMS_ZIP).as_deref(),
            Some("d".repeat(64).as_str())
        );
        // 清单里没有的资产 → None:他平台 / 他版本 / 拼接出的 `.tar.gz.zip`
        // / 仅前缀相同的 sidecar 名。
        for absent in [
            "zhuye-plugin-kms-0.1.0-x86_64-apple-darwin.tar.gz",
            "zhuye-plugin-kms-0.1.1-aarch64-apple-darwin.tar.gz",
            "zhuye-plugin-kms-0.1.0-aarch64-apple-darwin.tar.gz.zip",
            "zhuye-plugin-kms-0.1.0-aarch64-apple-darwin.tar.gz.sha256x",
        ] {
            assert!(
                checksum_from_sums_manifest(&sums, absent).is_none(),
                "{absent}"
            );
        }
        assert!(checksum_from_sums_manifest("", KMS_TGZ).is_none());
    }

    #[test]
    fn checksum_from_sums_manifest_tolerates_layout_variants() {
        let digest = "0123456789abcdef".repeat(4);
        // 二进制模式 ` *<name>` 标记、行尾 `\r\n`、首尾空行与切不出哈希的噪声行。
        let sums = format!("\r\n{digest} *{KMS_TGZ}\r\nnot-a-checksum-line\r\n\r\n");
        assert_eq!(
            checksum_from_sums_manifest(&sums, KMS_TGZ).as_deref(),
            Some(digest.as_str())
        );
        // 同一资产重复出现且哈希一致 → 仍可取用。
        let dup = sums_manifest(&[(KMS_TGZ, &digest), (KMS_TGZ, &digest)]);
        assert_eq!(
            checksum_from_sums_manifest(&dup, KMS_TGZ).as_deref(),
            Some(digest.as_str())
        );
    }

    #[test]
    fn checksum_from_sums_manifest_rejects_invalid_or_conflicting_entries() {
        // 哈希长度不足 / 含非十六进制字符 → None(不截断、不勉强比对)。
        for bad in [
            "a".repeat(63),
            format!("{}g", "a".repeat(63)),
            "z".repeat(64),
        ] {
            let sums = sums_manifest(&[(KMS_TGZ, bad.as_str())]);
            assert!(
                checksum_from_sums_manifest(&sums, KMS_TGZ).is_none(),
                "应拒绝无效哈希: {bad}"
            );
        }
        // 同一资产两条哈希不一致 → None(清单自相矛盾即不可信)。
        let conflict = sums_manifest(&[(KMS_TGZ, &"a".repeat(64)), (KMS_TGZ, &"b".repeat(64))]);
        assert!(checksum_from_sums_manifest(&conflict, KMS_TGZ).is_none());
    }

    #[tokio::test]
    async fn install_from_release_verifies_against_consolidated_sums_manifest() {
        let plugin_name = "kms";
        let archive = make_plugin_tar_gz(plugin_name);
        let sums = sums_manifest(&[(
            mock_asset_name(plugin_name).as_str(),
            sha256_hex_of(&archive).as_str(),
        )]);
        let server = mount_main_release_server(plugin_name, &archive, &sums).await;

        let plugins_root = tempfile::tempdir().unwrap();
        install_from_release_with(
            plugin_name,
            PluginScope::User,
            plugins_root.path(),
            Some(&format!("{}/releases/latest", server.uri())),
        )
        .await
        .expect("主 Release 聚合清单布局下应校验通过并安装成功");

        let state = std::fs::read_to_string(plugins_root.path().join("installed_plugins.json"))
            .expect("安装台账应落盘");
        assert!(state.contains("kms@inline"), "台账应含 kms@inline: {state}");
    }

    #[tokio::test]
    async fn tampered_sums_manifest_entry_fails_closed() {
        let plugin_name = "kms";
        let archive = make_plugin_tar_gz(plugin_name);
        // 篡改清单条目:前 8 位替换成 0,其余保持长度 64。
        let mut wrong = sha256_hex_of(&archive);
        wrong.replace_range(0..8, "00000000");
        let asset = mock_asset_name(plugin_name);
        let sums = sums_manifest(&[(asset.as_str(), wrong.as_str())]);
        let server = mount_main_release_server(plugin_name, &archive, &sums).await;

        let plugins_root = tempfile::tempdir().unwrap();
        let err = install_from_release_with(
            plugin_name,
            PluginScope::User,
            plugins_root.path(),
            Some(&format!("{}/releases/latest", server.uri())),
        )
        .await
        .expect_err("清单条目被篡改必须 fail-closed");
        let msg = format!("{err:#}");
        assert!(msg.contains("sha256 校验失败"), "错误应指明校验失败: {msg}");
        assert!(!plugins_root.path().join("installed_plugins.json").exists());
    }

    #[tokio::test]
    async fn sums_manifest_without_entry_fails_closed_without_sidecar_fallback() {
        // 聚合清单存在但缺该资产条目:即使惯用路径上挂着**正确**的 sidecar,
        // 也不得降级取用 —— 否则一份残缺清单就能绕过校验。
        let plugin_name = "kms";
        let archive = make_plugin_tar_gz(plugin_name);
        let sums = sums_manifest(&[(
            "zhuye-plugin-shell-0.1.0-aarch64-apple-darwin.tar.gz",
            sha256_hex_of(&archive).as_str(),
        )]);
        let server = mount_main_release_server(plugin_name, &archive, &sums).await;
        let asset = mock_asset_name(plugin_name);
        let sidecar = format!("{}  {asset}\n", sha256_hex_of(&archive));
        {
            use wiremock::matchers::{method, path};
            wiremock::Mock::given(method("GET"))
                .and(path(format!("/download/{asset}.sha256")))
                .respond_with(wiremock::ResponseTemplate::new(200).set_body_string(sidecar))
                .mount(&server)
                .await;
        }

        let plugins_root = tempfile::tempdir().unwrap();
        let err = install_from_release_with(
            plugin_name,
            PluginScope::User,
            plugins_root.path(),
            Some(&format!("{}/releases/latest", server.uri())),
        )
        .await
        .expect_err("清单缺条目必须 fail-closed");
        let msg = format!("{err:#}");
        assert!(
            msg.contains(SUMS_MANIFEST_ASSET),
            "错误应指向聚合清单: {msg}"
        );
        assert!(!plugins_root.path().join("installed_plugins.json").exists());
    }

    #[tokio::test]
    async fn install_from_release_fails_closed_when_release_has_no_checksum() {
        // 既无聚合清单也无 sidecar:在下载归档**之前**就拒绝,不浪费流量。
        let plugin_name = "kms";
        let asset = mock_asset_name(plugin_name);
        let server = wiremock::MockServer::start().await;
        {
            use wiremock::matchers::{method, path};
            wiremock::Mock::given(method("GET"))
                .and(path("/releases/latest"))
                .respond_with(wiremock::ResponseTemplate::new(200).set_body_json(
                    serde_json::json!({
                        "tag_name": "v9.9.9",
                        "assets": [
                            {"name": asset,
                             "browser_download_url": format!("{}/download/{asset}", server.uri())},
                        ]
                    }),
                ))
                .mount(&server)
                .await;
        }

        let plugins_root = tempfile::tempdir().unwrap();
        let err = install_from_release_with(
            plugin_name,
            PluginScope::User,
            plugins_root.path(),
            Some(&format!("{}/releases/latest", server.uri())),
        )
        .await
        .expect_err("无任何校验载体必须 fail-closed");
        let msg = format!("{err:#}");
        assert!(
            msg.contains(SUMS_MANIFEST_ASSET) && msg.contains(".sha256"),
            "错误应点明两种校验载体皆缺: {msg}"
        );
        // 校验和先于归档解析:归档端点不得被请求。
        let archive_requested = server
            .received_requests()
            .await
            .unwrap()
            .iter()
            .any(|req| req.url.path() == format!("/download/{asset}"));
        assert!(!archive_requested, "缺校验载体时不得下载归档");
    }

    #[test]
    fn github_token_domain_isolation_and_https_enforcement() {
        assert!(should_attach_github_token(
            &reqwest::Url::parse("https://api.github.com/repos/x/y/releases").unwrap()
        ));
        assert!(should_attach_github_token(
            &reqwest::Url::parse("https://github.com/x/y/releases/download/v1/a.tar.gz").unwrap()
        ));
        assert!(!should_attach_github_token(
            &reqwest::Url::parse("https://github.com.evil.com/a").unwrap()
        ));
        assert!(!should_attach_github_token(
            &reqwest::Url::parse("http://api.github.com/repos/x/y").unwrap()
        ));
        assert!(!should_attach_github_token(
            &reqwest::Url::parse("https://objects.githubusercontent.com/a").unwrap()
        ));

        // 非 HTTPS 请求在无匹配 mock override 时必须被拒绝。
        assert!(validate_release_url("http://example.com/a.tar.gz", None).is_err());
        let mock = AllowedMockOrigin::from_override(Some("http://127.0.0.1:4321/releases"));
        assert!(validate_release_url("http://127.0.0.1:4321/download/a", mock.as_ref()).is_ok());
        assert!(validate_release_url("http://evil.example.com/a", mock.as_ref()).is_err());
    }
}
