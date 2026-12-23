//! zhuye-cli — 终端交互与 headless 全能力统一 CLI 入口。
//!
//! 无子命令（默认）启动交互式 TUI；带子命令则走对应的 headless / 运行时控制路径
//! 并执行完即退出，使核心引擎 `zhuye-agent` 子模块暴露的全部能力均可在当前项目内
//! 直接通过 `zhuye-cli` 使用（含 `exec` / `serve` / `mcp-serve` / `eval` / `capabilities` /
//! `login` / `init` / `config` / `mcp` / `models` / `plugin` / `skill` / `lsp` / `hooks` /
//! `task` / `pipeline` / `secrets` / `doctor` / `session` / `traces` / `discussion` /
//! `preference` / `security` / `workspace` / `update` / `version`）。

use std::path::PathBuf;

use clap::{Parser, Subcommand};
use zhuye_cli::TuiArgs;
use zhuye_cli::cli::plugin::MarketplaceSourceKind;
use zhuye_exec::{ExecArgs, serve::ServeArgs};
use zhuye_plugin::state::PluginScope;

/// zhuye-cli 顶层 CLI。无子命令（默认）启动 TUI；带子命令走 headless 路径。
#[derive(Debug, Parser)]
#[command(
    name = "zhuye-cli",
    version,
    about = "ZhuYe-CLI — 终端交互界面与 Agent 运行时全功能 CLI（默认启动 TUI）"
)]
struct Cli {
    /// 工作目录（默认：当前目录）。在 dispatch 前通过 `set_current_dir`
    /// 应用，使 TUI 与子命令内部的 `current_dir()` 调用一致。
    #[arg(long, short = 'C', value_name = "PATH", global = true)]
    cwd: Option<PathBuf>,

    /// 可选子命令。`None`（默认）→ 启动 TUI；`Some(...)` → headless 执行。
    #[command(subcommand)]
    command: Option<Command>,

    /// TUI 参数（flatten 进顶层）。仅在没有子命令（TUI 模式）时生效；
    /// headless 模式下被忽略。
    #[command(flatten)]
    tui_args: TuiArgs,

    /// 内部自审接口：向 stdout 输出权威 slash 注册表与 picker 标题 JSON 后退出。
    #[arg(long = "dump-slash-registry", hide = true)]
    dump_slash_registry: bool,
}

/// 顶层子命令（完整对齐核心子模块能力）。
#[derive(Debug, Subcommand)]
enum Command {
    /// 执行单轮 headless 对话，并以 JSONL Event 流输出。
    Exec {
        #[command(flatten)]
        args: Box<ExecArgs>,
    },
    /// 常驻 stdio JSONL 会话服务（Python / TS SDK 的协议入口）。
    Serve {
        #[command(flatten)]
        args: Box<ServeArgs>,
    },
    /// 将工作区只读检索/图谱/记忆/任务/LSP 能力作为标准 MCP Server 通过 stdio 暴露。
    /// 注：`lsp_query` 会按用户 `config.toml` 启动本地 LSP 子进程。
    #[command(name = "mcp-serve")]
    McpServe {
        /// 允许暴露写类 MCP 工具（需同时传 `--token`；当前目录仅注册只读工具，此开关暂不开放写面）。
        #[arg(long)]
        allow_write: bool,
        /// 自暴露 MCP 工具白名单（可重复；缺省暴露全部只读工具）。
        #[arg(long = "tool", value_name = "NAME")]
        tools: Vec<String>,
        /// 写模式鉴权令牌（开启 `--allow-write` 时启动校验必填；stdio 传输暂不在逐请求路径校验）。
        #[arg(long)]
        token: Option<String>,
    },
    /// 配置 provider 凭据（Anthropic / OpenAI / Ollama / Google）。
    Login {
        /// Provider 名，默认 `anthropic`。
        #[arg(long, default_value = "anthropic")]
        provider: String,
        /// 通过参数而非 stdin 传入 API key（警告：可能暴露在 ps / shell 历史，脚本优先用 stdin）。
        #[arg(long)]
        api_key: Option<String>,
        /// 跳过 API key 长度校验。
        #[arg(long)]
        force: bool,
    },
    /// 在当前目录生成 `AGENTS.md` 项目上下文说明模板。
    Init {
        /// 覆盖已存在的 `AGENTS.md`。
        #[arg(long)]
        force: bool,
    },
    /// 列出 / 新增 / 删除 / 测试 / 显示 MCP server 配置与精选 catalog。
    Mcp {
        #[command(subcommand)]
        action: McpAction,
    },
    /// 查看或编辑 `~/.zhuye/config.toml`（show / set / unset / edit / ls）。
    Config {
        #[command(subcommand)]
        action: ConfigAction,
    },
    /// 加密密钥存储管理（AES-256-GCM，set 从 stdin 读入）。
    Secrets {
        #[command(subcommand)]
        action: SecretsAction,
    },
    /// 环境自检（config / rollout / mcp / lsp / plugins / 构建工具）与生效配置导出。
    Doctor {
        /// 对当前 provider 发起真实模型清单探测。
        #[arg(long)]
        check_network: bool,
        /// 输出当前生效配置的脱敏 JSON 快照。
        #[arg(long)]
        dump_config: bool,
    },
    /// 列出 / 挑选 provider 当前可用模型（实时查询接口）。
    Models {
        #[command(subcommand)]
        action: ModelsAction,
    },
    /// 离线评测（断言/Schema/pass@k 打分、场景脚本回放与 VCR 磁带检查）。
    Eval {
        #[command(subcommand)]
        action: EvalAction,
    },
    /// 安装 / 列出 / 启用 / 禁用 / 卸载插件与 marketplace。
    Plugin {
        #[command(subcommand)]
        action: PluginAction,
    },
    /// 从 GitHub 仓库安装技能包（`SKILL.md`）。
    Skill {
        #[command(subcommand)]
        action: SkillAction,
    },
    /// 列出 / 校验 `[lsp_servers.*]` 配置。
    Lsp {
        #[command(subcommand)]
        action: LspAction,
    },
    /// 内置与插件 hook 启停管理（状态持久化在 `[hooks].disabled`）。
    Hooks {
        #[command(subcommand)]
        action: HooksAction,
    },
    /// 结构化任务与团队管理（Task / TeamFile）。
    Task {
        #[command(subcommand)]
        action: TaskAction,
    },
    /// 运行 DAG 流水线与团队四阶段预设流水线。
    Pipeline {
        #[command(subcommand)]
        action: PipelineAction,
    },
    /// 列 / 看 / 删 / fork / rename / export / search 本地 session。
    Session {
        #[command(subcommand)]
        action: SessionAction,
    },
    /// 列 / 看本地 LLM 调用记录（`~/.zhuye/traces/model-io/`）。
    Traces {
        #[command(subcommand)]
        action: TracesAction,
    },
    /// Git 克隆 / 工作区同步状态。
    Workspace {
        #[command(subcommand)]
        action: WorkspaceAction,
    },
    /// 多 agent 讨论（run 执行与 ls 历史列表）。
    Discussion {
        #[command(subcommand)]
        action: DiscussionAction,
    },
    /// cargo audit 安全扫描。
    Security {
        #[command(subcommand)]
        action: SecurityAction,
    },
    /// 用户偏好确认与查看（个性化审批门；状态持久化在 `preferences.json`）。
    Preference {
        #[command(subcommand)]
        action: PreferenceAction,
    },
    /// 打印升级指引（离线，不联网）。
    Update {
        /// 仅作升级检查占位提示。
        #[arg(long)]
        check_only: bool,
    },
    /// 打印当前版本号。
    Version,
    /// 打印本二进制的协议能力清单（`Op` / `EventMsg` / `RolloutRecord` 线格式变体全集）。
    Capabilities {
        /// 以 JSON 输出机器可读清单。
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Subcommand)]
enum SkillAction {
    /// 从 GitHub 仓库（`owner/repo`，根含 `SKILL.md`）安装技能。
    Install {
        /// GitHub 仓库（`owner/repo` 或完整 URL）。
        repo: String,
        /// 目标安装目录（缺省 `~/.zhuye/skills`）。
        #[arg(long)]
        dir: Option<String>,
    },
    /// 为已安装技能目录生成 `skills.lock.json` 完整性锁文件。
    Lock {
        /// 技能根目录（默认 `$ZHUYE_HOME/skills`）。
        #[arg(long)]
        dir: Option<PathBuf>,
        /// 锁文件输出路径（默认 `<dir>/skills.lock.json`）。
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// 依据 `skills.lock.json` 执行 frozen 完整性校验。
    VerifyLock {
        /// 技能根目录（默认 `$ZHUYE_HOME/skills`）。
        #[arg(long)]
        dir: Option<PathBuf>,
        /// 锁文件路径（默认 `<dir>/skills.lock.json`）。
        #[arg(long)]
        lock_file: Option<PathBuf>,
    },
}

#[derive(Debug, Subcommand)]
enum SecretsAction {
    /// 加密存储一条密钥（明文从 stdin 读入，不出现在 argv）。
    Set { name: String },
    /// 解密并输出一条密钥到 stdout（警告：注意避免落入日志或终端录屏）。
    Get { name: String },
    /// 列出全部条目名称（不输出密钥值）。
    List,
    /// 删除一条密钥。
    Delete {
        name: String,
        #[arg(long, short = 'y')]
        yes: bool,
    },
}

#[derive(Debug, Subcommand)]
enum McpAction {
    /// 列出已配置的 MCP server。
    Ls,
    /// 新增 MCP server（`--command` 与 `--url` 互斥）。
    Add {
        name: String,
        #[arg(long, conflicts_with = "url")]
        command: Option<String>,
        #[arg(long, num_args = 0..)]
        args: Vec<String>,
        #[arg(long, conflicts_with = "command")]
        url: Option<String>,
        #[arg(long, num_args = 0..)]
        header: Vec<String>,
        #[arg(long, default_value_t = 30_000)]
        timeout_ms: u64,
    },
    /// 删除已配置的 MCP server。
    Remove { name: String },
    /// 浏览精选 MCP registry catalog。
    Registry {
        #[command(subcommand)]
        action: McpRegistryAction,
    },
    /// 启动指定 MCP server 并列出可用工具（验证配置可用性）。
    Test { name: String },
    /// 打印某个 server 的 TOML 配置（默认脱敏 headers / env / client_secret）。
    Show {
        name: String,
        /// 输出未脱敏原文（包含敏感凭据）。
        #[arg(long)]
        reveal: bool,
    },
    /// 为远程 HTTP/SSE MCP server 执行 OAuth PKCE 登录并保存令牌至 secrets。
    Auth { name: String },
    /// 作为标准 MCP Server (stdio) 暴露工作区只读检索/图谱/记忆/任务/LSP 能力。
    /// 注：`lsp_query` 会按用户 `config.toml` 启动本地 LSP 子进程。
    Serve {
        /// 允许暴露写类 MCP 工具（需同时传 `--token`；当前目录仅注册只读工具，此开关暂不开放写面）。
        #[arg(long)]
        allow_write: bool,
        /// 自暴露 MCP 工具白名单（可重复；缺省暴露全部只读工具）。
        #[arg(long = "tool", value_name = "NAME")]
        tools: Vec<String>,
        /// 写模式鉴权令牌（开启 `--allow-write` 时启动校验必填；stdio 传输暂不在逐请求路径校验）。
        #[arg(long)]
        token: Option<String>,
    },
}

#[derive(Debug, Subcommand)]
enum McpRegistryAction {
    /// 列出精选 MCP server 模板。
    Ls,
    /// 显示指定模板的安装指引。
    Show { id: String },
}

#[derive(Debug, Subcommand)]
enum ModelsAction {
    /// 列出 provider 当前可用模型。
    List {
        #[arg(long)]
        provider: Option<String>,
        #[arg(long)]
        free_only: bool,
        #[arg(long)]
        json: bool,
        #[arg(long)]
        timeout_secs: Option<u64>,
    },
    /// 挑选一个模型并输出其 id。
    Pick {
        #[arg(long)]
        provider: Option<String>,
        #[arg(long)]
        free_only: bool,
        #[arg(long)]
        prefer: Option<String>,
        #[arg(long)]
        timeout_secs: Option<u64>,
    },
}

#[derive(Debug, Subcommand)]
enum ConfigAction {
    /// 打印配置内容（默认对凭据脱敏）。
    Show {
        #[arg(long)]
        reveal: bool,
    },
    /// 设置单个配置项。
    Set { key: String, value: String },
    /// 重置某个配置项为默认值。
    Unset { key: String },
    /// 用 `$EDITOR` 打开 `config.toml`。
    Edit,
    /// 列出所有已知配置键与当前值（凭据脱敏）。
    Ls,
}

#[derive(Debug, Clone, Copy, clap::ValueEnum)]
enum CliPluginScope {
    Managed,
    User,
    Project,
    Local,
}

impl From<CliPluginScope> for PluginScope {
    fn from(s: CliPluginScope) -> Self {
        match s {
            CliPluginScope::Managed => PluginScope::Managed,
            CliPluginScope::User => PluginScope::User,
            CliPluginScope::Project => PluginScope::Project,
            CliPluginScope::Local => PluginScope::Local,
        }
    }
}

#[derive(Debug, Subcommand)]
enum PluginAction {
    /// 从本地目录、.tar.gz 归档、`<plugin>@<marketplace>` 或插件名（按平台自动从 `Asketisch/ZhuYe-Plugins` Release 下载安装）安装插件。
    Install {
        path: PathBuf,
        #[arg(long, value_enum, default_value_t = CliPluginScope::User)]
        scope: CliPluginScope,
    },
    /// 从 GitHub Release 直装平台匹配的插件包（默认 `Asketisch/ZhuYe-Plugins`，按浮动 `catalog` 索引解析并强制校验 `SHA256SUMS.txt`）。
    InstallRelease {
        /// 插件名（kebab-case），如 `shell` / `kms` / `git-tools`。
        name: String,
        /// Release 所在仓库 `owner/repo`（缺省取 `$ZHUYE_PLUGIN_REPO` 或 `Asketisch/ZhuYe-Plugins`）。
        #[arg(long)]
        repo: Option<String>,
        /// Release tag；缺省优先从浮动 `catalog` 索引解析插件独立 tag，否则回退 latest。
        #[arg(long)]
        tag: Option<String>,
        /// 目标 triple；缺省为当前宿主。
        #[arg(long)]
        triple: Option<String>,
        /// GitHub API 根（GitHub Enterprise 或测试桩）；缺省 `https://api.github.com`。
        #[arg(long)]
        api_base: Option<String>,
        /// 安装作用域（默认：user）。
        #[arg(long, value_enum, default_value_t = CliPluginScope::User)]
        scope: CliPluginScope,
    },
    /// 列出已安装插件。
    #[command(visible_alias = "ls")]
    List,
    /// 查看插件元数据详情。
    Info { id: String },
    /// 启用插件（写入 `config.toml`）。
    Enable { id: String },
    /// 禁用插件。
    Disable { id: String },
    /// 卸载插件并清理配置记录。
    Uninstall {
        id: String,
        #[arg(long, value_enum, default_value_t = CliPluginScope::User)]
        scope: CliPluginScope,
        #[arg(long, short = 'y')]
        yes: bool,
    },
    /// 打印插件清单 `plugin.toml` 原文。
    Show { id: String },
    /// 管理已知插件市场（marketplace）。
    Marketplace {
        #[command(subcommand)]
        action: MarketplaceAction,
    },
}

#[derive(Debug, Subcommand)]
enum MarketplaceAction {
    /// 列出已知 marketplace。
    Ls,
    /// 添加 marketplace 来源并同步元数据。
    Add {
        name: String,
        #[arg(long, value_enum)]
        from: MarketplaceSourceKind,
        #[arg(long)]
        repo: Option<String>,
        #[arg(long)]
        url: Option<String>,
        #[arg(long)]
        r#ref: Option<String>,
        #[arg(long)]
        sha: Option<String>,
        #[arg(long)]
        path: Option<String>,
    },
    /// 移除已知 marketplace 并清理缓存。
    Remove { name: String },
    /// 增量刷新单个或全部 `auto_update` marketplace。
    Refresh {
        #[arg(long)]
        name: Option<String>,
    },
    /// 按 GitHub topic 搜索公开插件仓库。
    Discover {
        #[arg(long, default_value = "zhuye-plugin")]
        topic: String,
        #[arg(long, default_value_t = 20)]
        limit: usize,
    },
}

#[derive(Debug, Subcommand)]
enum HooksAction {
    /// 列出已注册 hook 及启停状态。
    Ls,
    /// 禁用指定 hook。
    Disable { name: String },
    /// 启用指定 hook。
    Enable { name: String },
}

#[derive(Debug, Subcommand)]
enum LspAction {
    /// 列出已配置的 LSP server。
    #[command(visible_alias = "ls")]
    List,
    /// 查看指定 LSP server 详细配置与强类型校验状态。
    Status { name: String },
}

#[derive(Debug, Subcommand)]
enum TaskAction {
    /// 列出全部或指定列表下的任务。
    Ls {
        #[arg(long)]
        list: Option<String>,
        #[arg(long)]
        include_deleted: bool,
    },
    /// 显示单个任务详情。
    Show {
        #[arg(long)]
        list: String,
        task_id: u32,
    },
    /// 创建新任务。
    Create {
        #[arg(long)]
        subject: String,
        #[arg(long, default_value = "")]
        description: String,
        #[arg(long, default_value = "")]
        list: String,
        #[arg(long)]
        active_form: Option<String>,
    },
    /// 更新任务状态或标题。
    Update {
        task_id: u32,
        #[arg(long)]
        list: String,
        #[arg(long)]
        status: Option<String>,
        #[arg(long)]
        subject: Option<String>,
    },
    /// 物理删除单个任务。
    Stop {
        task_id: u32,
        #[arg(long)]
        list: String,
    },
    /// 清理指定团队或列表下的全部任务文件。
    Purge {
        #[arg(long)]
        team: Option<String>,
        #[arg(long)]
        list: Option<String>,
        #[arg(long, short = 'y')]
        yes: bool,
    },
    /// 团队定义管理子命令。
    Team {
        #[command(subcommand)]
        action: TeamAction,
    },
}

#[derive(Debug, Subcommand)]
enum TeamAction {
    /// 列出所有团队。
    Ls,
    /// 显示单个团队详情。
    Show { name: String },
    /// 创建仅含 team-lead 的新团队。
    Create {
        name: String,
        #[arg(long)]
        description: Option<String>,
    },
    /// 删除团队定义文件。
    Delete {
        name: String,
        #[arg(long, short = 'y')]
        yes: bool,
    },
    /// 同步团队成员 spec 到子代理工厂。
    Sync {
        #[arg(long)]
        list_specs: bool,
    },
}

#[derive(Debug, Subcommand)]
enum PipelineAction {
    /// 运行 `pipeline.toml` 定义的 DAG 流水线。
    Run {
        #[arg(long, short = 'c', value_name = "PATH")]
        config: PathBuf,
        #[arg(long)]
        topic: String,
        #[arg(long)]
        failure_policy: Option<String>,
        #[arg(long, short = 'o', value_name = "FILE")]
        output: Option<PathBuf>,
        #[arg(long = "input", value_name = "KEY=VALUE")]
        inputs: Vec<String>,
    },
    /// 运行团队四阶段预设流水线（plan → prd → exec → verify）。
    Team {
        name: String,
        #[arg(long)]
        topic: String,
    },
}

/// `preference` 二级子命令（个性化审批门的用户侧）。
#[derive(Debug, Subcommand)]
enum PreferenceAction {
    /// 列全部偏好与状态（pending 项待用户确认，active 项参与注入）。
    Ls,
    /// 确认偏好（pending → active；模型经 preference 工具观察的项在此放行）。
    Accept {
        /// 待确认的偏好 key。
        key: String,
    },
    /// 拒绝偏好（该 key 不再被学习）。
    Reject {
        /// 待拒绝的偏好 key。
        key: String,
    },
    /// 删除偏好（「忘掉这条」）。
    Forget {
        /// 待删除的偏好 key。
        key: String,
    },
}

/// `discussion` 二级子命令。
#[derive(Debug, Subcommand)]
enum DiscussionAction {
    /// 按 discussion.toml 跑一轮多 agent 讨论。
    Run {
        /// discussion.toml 路径。
        #[arg(long, short = 'c', value_name = "PATH")]
        config: PathBuf,
        /// transcript 落盘路径（缺省 → 打印到 stdout）。
        #[arg(long, short = 'o', value_name = "FILE")]
        output: Option<PathBuf>,
    },
    /// 列出历史多 agent 讨论会话。
    Ls {
        /// 可选：按特定 discussion id（UUID）过滤。
        #[arg(long)]
        discussion_id: Option<String>,
    },
}

/// `eval` 二级子命令。
#[derive(Debug, Subcommand)]
enum EvalAction {
    /// 对评测用例集 JSON（或分离的 `--outputs` 文件）执行确定性评分与 pass@k 汇总。
    Score {
        /// 评测集 JSON 文件路径（支持 `{cases, outputs}` / `{cases, trials}` 或 `Vec<EvalCase>`）。
        suite: PathBuf,
        /// 可选的独立输出 JSON 文件（与 `Vec<EvalCase>` 配对）。
        #[arg(long)]
        outputs: Option<PathBuf>,
        /// 指定试验采样 k，启用 `pass@k` / `pass^k` 统计输出。
        #[arg(long)]
        k: Option<usize>,
        /// 以结构化 JSON 输出报告。
        #[arg(long)]
        json: bool,
    },
    /// 在临时隔离工作区运行 `EvalScenario` 端到端离线回放。
    Scenario {
        /// 场景 JSON 文件路径。
        scenario: PathBuf,
        /// 以结构化 JSON 输出报告。
        #[arg(long)]
        json: bool,
    },
    /// 检查 VCR 离线磁带文件格式与录制条目摘要。
    VcrCheck {
        /// VCR 磁带 JSON 文件路径。
        cassette: PathBuf,
        /// 以结构化 JSON 输出磁带内容。
        #[arg(long)]
        json: bool,
    },
}

/// `security` 二级子命令。
#[derive(Debug, Subcommand)]
enum SecurityAction {
    /// 跑 `cargo audit` 并打印报告（cargo-audit 不可用时如实降级）。
    Audit {
        /// 扫描目录（缺省 → 当前目录）。
        #[arg(long, value_name = "PATH")]
        workspace: Option<PathBuf>,
    },
    /// 校验审计日志（`audit.jsonl`）的 SHA-256 防篡改哈希链。
    AuditVerify {
        /// `audit.jsonl` 文件或目录路径（默认 `$ZHUYE_HOME/audit.jsonl`）。
        #[arg(long)]
        path: Option<PathBuf>,
        /// 以 JSON 格式输出验证报告。
        #[arg(long)]
        json: bool,
    },
}

/// `workspace` 二级子命令。
#[derive(Debug, Subcommand)]
enum WorkspaceAction {
    /// 打印当前工作区同步提示。
    Ls,
    /// 克隆远程仓库到本地目录。
    Clone {
        /// 远程仓库 URL。
        url: String,
        /// 目标目录（缺省 → 用仓库名）。
        #[arg(long, value_name = "DIR")]
        dest: Option<PathBuf>,
        /// 分支 / tag。
        #[arg(long, value_name = "NAME")]
        branch: Option<String>,
        /// 浅克隆深度（0 = 全量）。
        #[arg(long, default_value_t = 0)]
        depth: u32,
    },
}

/// `session` 二级子命令。
#[derive(Debug, Subcommand)]
enum SessionAction {
    /// 列出本地 session（默认 20 条）。
    Ls {
        #[arg(long, short = 'n', default_value_t = 20)]
        limit: usize,
        #[arg(long, value_name = "SUBSTR")]
        model: Option<String>,
    },
    /// 显示某 session 元数据 + 前 5 条消息预览。
    Show { id: String },
    /// 删除某 session 文件。
    Rm {
        id: String,
        #[arg(long, short = 'y')]
        yes: bool,
    },
    /// fork 父会话截止当前完整历史到新子会话。
    Fork {
        id: String,
        #[arg(long, value_name = "NAME")]
        branch: Option<String>,
    },
    /// 给会话设置人可读名称。
    Rename { id: String, name: String },
    /// 把会话导出为人类可读 markdown。
    Export {
        id: String,
        #[arg(long, short = 'o', value_name = "FILE")]
        out: Option<PathBuf>,
    },
    /// 跨会话按模型汇总 token 用量（v1.x 模型级统计）。
    Stats {
        /// 只统计该 workspace 下的会话（缺省 → 全部会话）。
        #[arg(long, value_name = "PATH")]
        workspace: Option<String>,
    },
    /// 跨会话全文搜索（找回历史错误信息或对话片段）。
    Search {
        /// 搜索词（大小写不敏感子串）。
        query: String,
        /// 命中数上限（默认 50）。
        #[arg(long, short = 'n', default_value_t = 50)]
        limit: usize,
        /// 以 JSON 行输出（便于脚本消费）。
        #[arg(long)]
        json: bool,
    },
}

/// `traces` 二级子命令。
#[derive(Debug, Subcommand)]
enum TracesAction {
    /// 列出本地 LLM 调用 session（默认 20 条）。
    Ls {
        #[arg(long, short = 'n', default_value_t = 20)]
        limit: usize,
    },
    /// 显示某 session 的逐条 LLM 调用详情。
    Show { id: String },
    /// 展示 span 日志（含失败调用 `model.request.failed`）。
    Spans {
        /// 只看某 session 的事件（完整 UUID 或前缀）；缺省 → 全部。
        id: Option<String>,
        /// 回看最近 N 天（默认 7）。
        #[arg(long, short = 'd', default_value_t = 7)]
        days: usize,
    },
}

/// 构造多线程 tokio runtime 执行异步 CLI 子命令。
fn block_on_cli<F: std::future::Future>(fut: F) -> anyhow::Result<F::Output> {
    let rt = tokio::runtime::Runtime::new()
        .map_err(|e| anyhow::anyhow!("tokio runtime 初始化失败: {e}"))?;
    Ok(rt.block_on(fut))
}

fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    if cli.dump_slash_registry {
        println!("{}", zhuye_cli::dump_slash_registry_json());
        return Ok(());
    }
    // 全局 `--cwd` / `-C`：最早应用，后续 `current_dir()` / 配置路径均基于此。
    if let Some(p) = &cli.cwd {
        std::env::set_current_dir(p).map_err(|e| anyhow::anyhow!("--cwd {}: {e}", p.display()))?;
    }
    match cli.command {
        None => zhuye_cli::run(cli.tui_args),
        Some(Command::Exec { args }) => zhuye_exec::run(*args),
        Some(Command::Serve { args }) => zhuye_exec::serve::run_serve(*args),
        Some(Command::McpServe {
            allow_write,
            tools,
            token,
        }) => block_on_cli(zhuye_cli::cli::mcp_serve::run(allow_write, token, tools))?,
        Some(Command::Login {
            provider,
            api_key,
            force,
        }) => zhuye_cli::cli::login::run(&provider, api_key, force),
        Some(Command::Init { force }) => {
            let (path, written) = zhuye_cli::cli::init::run(force)?;
            if written {
                println!("created {}", path.display());
            } else {
                println!(
                    "{} already exists (pass --force to overwrite)",
                    path.display()
                );
            }
            Ok(())
        }
        Some(Command::Mcp { action }) => match action {
            McpAction::Ls => zhuye_cli::cli::mcp::ls(),
            McpAction::Add {
                name,
                command,
                args,
                url,
                header,
                timeout_ms,
            } => zhuye_cli::cli::mcp::add(&name, command, args, url, header, timeout_ms),
            McpAction::Remove { name } => zhuye_cli::cli::mcp::remove(&name),
            McpAction::Registry { action: ra } => match ra {
                McpRegistryAction::Ls => zhuye_cli::cli::mcp::registry_ls(),
                McpRegistryAction::Show { id } => zhuye_cli::cli::mcp::registry_show(&id),
            },
            McpAction::Test { name } => block_on_cli(zhuye_cli::cli::mcp::test(&name))?,
            McpAction::Show { name, reveal } => zhuye_cli::cli::mcp::show(&name, reveal),
            McpAction::Auth { name } => block_on_cli(zhuye_cli::cli::mcp::auth(&name))?,
            McpAction::Serve {
                allow_write,
                tools,
                token,
            } => block_on_cli(zhuye_cli::cli::mcp_serve::run(allow_write, token, tools))?,
        },
        Some(Command::Config { action }) => match action {
            ConfigAction::Show { reveal } => zhuye_cli::cli::config::show(reveal),
            ConfigAction::Set { key, value } => zhuye_cli::cli::config::set(&key, &value),
            ConfigAction::Unset { key } => zhuye_cli::cli::config::unset(&key),
            ConfigAction::Edit => zhuye_cli::cli::config::edit(),
            ConfigAction::Ls => zhuye_cli::cli::config::ls(),
        },
        Some(Command::Secrets { action }) => match action {
            SecretsAction::Set { name } => zhuye_cli::cli::secrets::set(&name),
            SecretsAction::Get { name } => zhuye_cli::cli::secrets::get(&name),
            SecretsAction::List => zhuye_cli::cli::secrets::list(),
            SecretsAction::Delete { name, yes } => zhuye_cli::cli::secrets::delete(&name, yes),
        },
        Some(Command::Doctor {
            check_network,
            dump_config,
        }) => block_on_cli(zhuye_cli::cli::doctor::run(check_network, dump_config))?,
        Some(Command::Models { action }) => {
            let code = match action {
                ModelsAction::List {
                    provider,
                    free_only,
                    json,
                    timeout_secs,
                } => block_on_cli(zhuye_cli::cli::models::list(
                    zhuye_cli::cli::models::ListArgs {
                        provider,
                        free_only,
                        json,
                        timeout_secs,
                    },
                ))??,
                ModelsAction::Pick {
                    provider,
                    free_only,
                    prefer,
                    timeout_secs,
                } => block_on_cli(zhuye_cli::cli::models::pick(
                    zhuye_cli::cli::models::PickArgs {
                        provider,
                        free_only,
                        prefer,
                        timeout_secs,
                    },
                ))??,
            };
            if code != 0 {
                std::process::exit(code);
            }
            Ok(())
        }
        Some(Command::Plugin { action }) => match action {
            PluginAction::Install { path, scope } => {
                block_on_cli(zhuye_cli::cli::plugin::install(&path, scope.into()))?
            }
            PluginAction::InstallRelease {
                name,
                repo,
                tag,
                triple,
                api_base,
                scope,
            } => block_on_cli(zhuye_cli::cli::plugin::release::install_release(
                &name,
                repo.as_deref(),
                tag.as_deref(),
                triple.as_deref(),
                api_base.as_deref(),
                scope.into(),
            ))?,
            PluginAction::List => zhuye_cli::cli::plugin::list(),
            PluginAction::Info { id } => zhuye_cli::cli::plugin::info(&id),
            PluginAction::Enable { id } => zhuye_cli::cli::plugin::enable(&id),
            PluginAction::Disable { id } => zhuye_cli::cli::plugin::disable(&id),
            PluginAction::Uninstall { id, scope, yes } => {
                zhuye_cli::cli::plugin::uninstall(&id, scope.into(), yes)
            }
            PluginAction::Show { id } => zhuye_cli::cli::plugin::show_manifest(&id),
            PluginAction::Marketplace { action: ma } => match ma {
                MarketplaceAction::Ls => zhuye_cli::cli::plugin::marketplace::marketplace_ls(),
                MarketplaceAction::Add {
                    name,
                    from,
                    repo,
                    url,
                    r#ref,
                    sha,
                    path,
                } => block_on_cli(zhuye_cli::cli::plugin::marketplace::marketplace_add(
                    &name, from, repo, url, r#ref, sha, path,
                ))?,
                MarketplaceAction::Remove { name } => {
                    zhuye_cli::cli::plugin::marketplace::marketplace_remove(&name)
                }
                MarketplaceAction::Refresh { name } => block_on_cli(
                    zhuye_cli::cli::plugin::marketplace::marketplace_refresh(name.as_deref()),
                )?,
                MarketplaceAction::Discover { topic, limit } => block_on_cli(
                    zhuye_cli::cli::plugin::marketplace::marketplace_discover(&topic, limit),
                )?,
            },
        },
        Some(Command::Skill { action }) => match action {
            SkillAction::Install { repo, dir } => block_on_cli(
                zhuye_cli::cli::plugin::marketplace::skill_install(&repo, dir.as_deref()),
            )?,
            SkillAction::Lock { dir, out } => {
                let skills_dir = match dir {
                    Some(d) => d,
                    None => zhuye_fs::data_dir()
                        .ok_or_else(|| anyhow::anyhow!("无法解析用户数据目录，请传入 --dir"))?
                        .join("skills"),
                };
                let lock_path = out.unwrap_or_else(|| skills_dir.join("skills.lock.json"));
                let lock =
                    zhuye_skills::market::supply_chain::generate_lock_for_directory(&skills_dir)
                        .map_err(|e| anyhow::anyhow!(e))?;
                lock.save_to_file(&lock_path)?;
                println!(
                    "已写入技能锁文件：{}（共 {} 项）",
                    lock_path.display(),
                    lock.len()
                );
                Ok(())
            }
            SkillAction::VerifyLock { dir, lock_file } => {
                let skills_dir = match dir {
                    Some(d) => d,
                    None => zhuye_fs::data_dir()
                        .ok_or_else(|| anyhow::anyhow!("无法解析用户数据目录，请传入 --dir"))?
                        .join("skills"),
                };
                let lock_path = lock_file.unwrap_or_else(|| skills_dir.join("skills.lock.json"));
                let lock =
                    zhuye_skills::market::supply_chain::SkillsLock::load_from_file(&lock_path)
                        .map_err(|e| anyhow::anyhow!(e))?
                        .ok_or_else(|| anyhow::anyhow!("锁文件不存在：{}", lock_path.display()))?;
                let mismatches = lock
                    .verify_directory(&skills_dir)
                    .map_err(|e| anyhow::anyhow!(e))?;
                if mismatches.is_empty() {
                    println!(
                        "技能完整性校验通过：{}（共 {} 项）",
                        lock_path.display(),
                        lock.len()
                    );
                    Ok(())
                } else {
                    for m in &mismatches {
                        eprintln!(
                            "锁不一致 {}: expected={}, actual={:?}",
                            m.name, m.expected, m.actual
                        );
                    }
                    anyhow::bail!("技能完整性校验失败（{} 项不一致）", mismatches.len());
                }
            }
        },
        Some(Command::Lsp { action }) => match action {
            LspAction::List => zhuye_cli::cli::lsp::list(),
            LspAction::Status { name } => zhuye_cli::cli::lsp::status(&name),
        },
        Some(Command::Hooks { action }) => match action {
            HooksAction::Ls => zhuye_cli::cli::hooks::ls(),
            HooksAction::Disable { name } => zhuye_cli::cli::hooks::disable(&name),
            HooksAction::Enable { name } => zhuye_cli::cli::hooks::enable(&name),
        },
        Some(Command::Task { action }) => match action {
            TaskAction::Ls {
                list,
                include_deleted,
            } => block_on_cli(zhuye_cli::cli::task::ls(list.as_deref(), include_deleted))?,
            TaskAction::Show { list, task_id } => {
                block_on_cli(zhuye_cli::cli::task::show(&list, task_id))?
            }
            TaskAction::Create {
                subject,
                description,
                list,
                active_form,
            } => {
                let list_id = if list.is_empty() {
                    std::env::var("USER")
                        .or_else(|_| std::env::var("USERNAME"))
                        .unwrap_or_else(|_| "default".to_string())
                } else {
                    list
                };
                block_on_cli(zhuye_cli::cli::task::create(
                    &subject,
                    &description,
                    &list_id,
                    active_form.as_deref(),
                ))?
            }
            TaskAction::Update {
                task_id,
                list,
                status,
                subject,
            } => block_on_cli(zhuye_cli::cli::task::update(
                task_id,
                &list,
                status.as_deref(),
                subject.as_deref(),
            ))?,
            TaskAction::Stop { task_id, list } => {
                block_on_cli(zhuye_cli::cli::task::stop(&list, task_id))?
            }
            TaskAction::Purge { team, list, yes } => {
                zhuye_cli::cli::task::purge(team.as_deref(), list.as_deref(), yes)
            }
            TaskAction::Team { action: ta } => match ta {
                TeamAction::Ls => block_on_cli(zhuye_cli::cli::task::team_ls())?,
                TeamAction::Show { name } => block_on_cli(zhuye_cli::cli::task::team_show(&name))?,
                TeamAction::Create { name, description } => block_on_cli(
                    zhuye_cli::cli::task::team_create(&name, description.as_deref()),
                )?,
                TeamAction::Delete { name, yes } => {
                    block_on_cli(zhuye_cli::cli::task::team_delete(&name, yes))?
                }
                TeamAction::Sync { list_specs } => {
                    block_on_cli(zhuye_cli::cli::task::team_sync(list_specs))?
                }
            },
        },
        Some(Command::Pipeline { action }) => match action {
            PipelineAction::Run {
                config,
                topic,
                failure_policy,
                output,
                inputs,
            } => block_on_cli(zhuye_cli::cli::pipeline::run(
                &config,
                &topic,
                failure_policy.as_deref(),
                output.as_deref(),
                &inputs,
            ))?,
            PipelineAction::Team { name, topic } => {
                block_on_cli(zhuye_cli::cli::pipeline::run_team(&name, &topic))?
            }
        },
        Some(Command::Session { action }) => match action {
            SessionAction::Ls { limit, model } => {
                zhuye_cli::cli::session::ls(limit, model.as_deref())
            }
            SessionAction::Show { id } => zhuye_cli::cli::session::show(&id),
            SessionAction::Rm { id, yes } => zhuye_cli::cli::session::rm(&id, yes),
            SessionAction::Fork { id, branch } => {
                zhuye_cli::cli::session::fork(&id, branch.as_deref())
            }
            SessionAction::Rename { id, name } => zhuye_cli::cli::session::rename(&id, &name),
            SessionAction::Export { id, out } => {
                zhuye_cli::cli::session::export(&id, out.as_deref())
            }
            SessionAction::Stats { workspace } => {
                zhuye_cli::cli::session::stats(workspace.as_deref())
            }
            SessionAction::Search { query, limit, json } => {
                zhuye_cli::cli::session::search(&query, limit, json)
            }
        },
        Some(Command::Workspace { action }) => match action {
            WorkspaceAction::Ls => zhuye_cli::cli::workspace::hint(),
            WorkspaceAction::Clone {
                url,
                dest,
                branch,
                depth,
            } => zhuye_cli::cli::workspace::clone(url, dest, branch, depth),
        },
        Some(Command::Discussion { action }) => match action {
            DiscussionAction::Run { config, output } => {
                block_on_cli(zhuye_cli::cli::discussion::run(config, output))?
            }
            DiscussionAction::Ls { discussion_id } => {
                zhuye_cli::cli::discussion::ls(discussion_id.as_deref())
            }
        },
        Some(Command::Eval { action }) => match action {
            EvalAction::Score {
                suite,
                outputs,
                k,
                json,
            } => zhuye_cli::cli::eval::run_score(&suite, outputs.as_deref(), k, json),
            EvalAction::Scenario { scenario, json } => {
                block_on_cli(zhuye_cli::cli::eval::run_scenario(&scenario, json))?
            }
            EvalAction::VcrCheck { cassette, json } => {
                zhuye_cli::cli::eval::check_vcr_cassette(&cassette, json)
            }
        },
        Some(Command::Security { action }) => match action {
            SecurityAction::Audit { workspace } => zhuye_cli::cli::security::audit(workspace),
            SecurityAction::AuditVerify { path, json } => {
                zhuye_cli::cli::security::audit_verify(path, json)
            }
        },
        Some(Command::Preference { action }) => match action {
            PreferenceAction::Ls => zhuye_cli::cli::preference::ls(),
            PreferenceAction::Accept { key } => zhuye_cli::cli::preference::accept(&key),
            PreferenceAction::Reject { key } => zhuye_cli::cli::preference::reject(&key),
            PreferenceAction::Forget { key } => zhuye_cli::cli::preference::forget(&key),
        },
        Some(Command::Traces { action }) => match action {
            TracesAction::Ls { limit } => zhuye_cli::cli::traces::ls(limit),
            TracesAction::Show { id } => zhuye_cli::cli::traces::show(&id),
            TracesAction::Spans { id, days } => zhuye_cli::cli::traces::spans(id.as_deref(), days),
        },
        Some(Command::Update { check_only }) => zhuye_cli::cli::update::run(check_only),
        Some(Command::Version) => {
            println!("zhuye-cli {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        Some(Command::Capabilities { json }) => zhuye_cli::cli::capabilities::run(json),
    }
}

#[cfg(test)]
mod tests {
    use clap::CommandFactory;

    #[test]
    fn clap_cli_tree_is_valid() {
        super::Cli::command().debug_assert();
    }
}
