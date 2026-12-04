# 第 1 章：安装、构建与快速上手

<p align="center">  <b>中文</b> · <a href="01-installation-and-quickstart.en.md">English</a>  </p>

> 本章介绍如何获取 ZhuYe-CLI、从源码编译与安装、完成最小可用的模型配置，并理解首次启动后的 TUI 界面布局与命令行启动参数。

---

## 1.1 系统与环境要求

- **操作系统**：macOS（完整支持，含 Seatbelt 沙箱）、Linux（需内核支持 Landlock ABI v3 + seccomp 以启用 OS 级沙箱，仅限 x86_64 / aarch64）、Windows（支持基础运行与 ConPTY，但 OS 级沙箱暂未接入 spawn 路径）。
- **终端环境**：交互式 TUI 必须运行在真实 TTY 终端下。若 `stdin` 或 `stdout` 为管道或重定向（非 TTY），进程会立即报错退出：`stdin/stdout is not a terminal (Device not configured)`。
- **构建工具链（从源码编译时）**：
  - Rust stable 工具链（仓库根目录 `rust-toolchain.toml` 锁定 `stable`，Edition 2024，MSRV `1.89`）。
  - `git`（需完整拉取 `zhuye-agent` submodule）。
  - 可选：`make`、`cargo-nextest`。

---

## 1.2 获取与编译安装

### 方式一：使用预编译分发包（Release）

如果从 GitHub Releases 下载了对应平台的 `.tar.gz` 或 `.zip` 分发包，解压后将 `zhuye-cli` 可执行文件放入 `PATH` 目录（如 `/usr/local/bin` 或 `~/.local/bin`）即可。

### 方式二：从源码编译

务必使用 `--recursive` 克隆，确保核心引擎 submodule `zhuye-agent` 一并拉取：

```bash
git clone --recursive https://github.com/Asketisch/ZhuYe-CLI.git
cd ZhuYe-CLI
```

如果此前克隆时忘记加 `--recursive`，可执行：

```bash
git submodule update --init --recursive
```

选择适合的构建命令：

```bash
# 1. 标准 Release 构建（开启 thin LTO + strip，产物体积最小、运行最快）
make build
# 产物位置：./target/release/zhuye-cli

# 2. 快速 Release 构建（关闭 LTO、开启增量编译，适合本地频繁迭代）
./scripts/build.sh --fast
# 产物位置：./target/release-fast/zhuye-cli

# 3. 直接构建并启动 TUI
make run

# 4. 安装到系统路径
make install                 # 默认安装到 /usr/local/bin（可能需要 sudo）
./scripts/install.sh --local # 安装到 ~/.local/bin（无需 root 权限）

# 5. 构建当前平台分发包到 dist/
make dist
```

### 清理构建缓存

本地迭代产生大量 `incremental` 缓存时，可用 `Makefile` 提供的垃圾回收目标释放磁盘空间：

```bash
make gc       # 清理所有 profile 下的 incremental 缓存（不影响依赖缓存）
make gc-deep  # 深度清理：额外清理 deps/.fingerprint/examples（保留最终二进制）
```

---

## 1.3 配置第一个模型

ZhuYe-CLI 在启动前必须能解析出**至少一个可用模型组**和**有效模型名称**，否则会快速失败并提示配置 `[[model_group]]`。以下提供三种最简单的起步方式：

### 方式 A：环境变量快速起步（Anthropic / OpenAI）

当使用官方 Anthropic 或 OpenAI 接口时，只需设置对应环境变量即可直接启动（引擎会隐式回退到 `anthropic` / `openai` 模型组）：

```bash
# 使用 Anthropic
export ANTHROPIC_API_KEY="sk-ant-..."

# 或使用 OpenAI
export OPENAI_API_KEY="sk-..."

zhuye-cli
```

> **注意**：自配置格式 v2 起，只有组 `id` 为 `anthropic`、`openai`、`ollama`、`google` 时才提供环境变量凭据兜底（`ANTHROPIC_API_KEY`、`OPENAI_API_KEY`、`OLLAMA_HOST`/`OLLAMA_API_KEY`、`GEMINI_API_KEY`/`GOOGLE_API_KEY`）。自定义组名不会读取环境变量，必须在配置文件中填写 `api_key`。

### 方式 B：通过 `~/.zhuye/config.toml` 配置模型组（推荐）

创建或编辑 `~/.zhuye/config.toml`：

```toml
[active]
group = "my-openai"

[[model_group]]
id = "my-openai"
label = "OpenAI Compatible Gateway"
endpoint = "openai"                         # 可选: openai | anthropic | ollama | google
base_url = "https://api.openai.com/v1"      # 替换为你的网关地址
api_key = "sk-..."                          # 免 key 本地网关可留空 ""
model = "gpt-4o"                            # 也可填 "free" 自动发现免费模型
```

更多模型组、多凭据池、Ollama 参数及路由配置请见 [第 4 章：模型接入、智能路由、配额与缓存优化](04-models-routing-and-quotas.md)。

### 方式 C：离线零网络体验（内置 Mock 模式）

无需任何 API Key 或网络连接，适合验证安装、熟悉快捷键与界面流程：

```bash
ZHUYE_MODEL=mock/mock-1 zhuye-cli
```

---

## 1.4 启动命令与 CLI 参数大全

不带子命令执行 `zhuye-cli` 默认进入交互式 TUI。完整启动参数如下：

```text
zhuye-cli [OPTIONS] [COMMAND]
```

### 全局参数（TUI 与 Headless 子命令通用）

| 参数 | 短标志 | 说明 |
|---|---|---|
| `--cwd <PATH>` | `-C <PATH>` | 在执行任何逻辑前切换当前工作目录（影响相对路径、工作区配置探测与工具沙箱根目录） |
| `--help` | `-h` | 打印帮助信息 |
| `--version` | `-V` | 打印版本号 |

### TUI 专属启动参数

| 参数 | 短标志 / 别名 | 互斥关系 | 说明 |
|---|---|---|---|
| `--prompt <TEXT>` | — | — | 启动 TUI 后立即自动提交该 prompt 作为首轮对话 |
| `--continue-last` | `-c` | 与 `-r` / `--resume` 互斥 | 恢复最近一次本地会话，自动回放历史消息并续写原会话文件 |
| `--resume-by <N>` | `-r <N>` | 与 `-c` / `--resume` 互斥 | 按序号恢复最近的会话（`1` 为最新，`2` 为第二新，按时间倒序） |
| `--resume <ID>` | — | 与 `-c` / `-r` 互斥 | 按会话 UUID 或至少 **4 位字符的唯一前缀** 恢复指定会话 |
| `--plan-mode` | — | 与 `--full-auto` 互斥 | 启动即进入只读 **Plan Mode**（启用 `PlanModeGate` 拦截写操作） |
| `--full-auto` | `--yolo` | 与 `--plan-mode` 互斥 | 启动即进入 **Bubble 完全托管模式**：非高危工具自动通知式放行，高危操作仍强制人工确认 |
| `--fullscreen` | — | — | 启动即进入终端备用屏（Alternate Screen）全屏模式，等价于环境变量 `ZHUYE_CLI_FULLSCREEN=1` |
| `--auto-root` | — | — | 从当前目录向上自动探测项目根目录（首个包含 `.git`、`Cargo.toml` 或 `.zhuye/` 的目录）作为工作区 |
| `--ephemeral-tasks` | — | — | 使用纯内存 Task 存储，不持久化任务到磁盘 |
| `--ephemeral-teams` | — | — | 使用纯内存 Team 存储，不持久化团队状态到磁盘 |

### 常见启动组合示例

```bash
# 指定项目目录并自动探测 git 根，直接进入 Plan 模式发起任务
zhuye-cli -C ./packages/app --auto-root --plan-mode --prompt "梳理鉴权模块重构方案"

# 恢复昨天某个会话（支持 4+ 字符前缀），并在全屏模式下查看历史
zhuye-cli --resume a1b2c3d4 --fullscreen

# 继续上一次会话，使用完全托管模式
zhuye-cli -c --full-auto
```

---

## 1.5 初识首屏界面

全新启动 TUI（非 `--resume`/`-c`/`-r` 恢复场景）时，屏幕由上至下包含四个区域：

1. **欢迎 Banner 区**：
   - 包含字符点阵 Logo 与 `ZhuYe` 块字形标题，显示当前版本及 `/help for commands` 提示。
   - **智能收起策略**：通过 `-c` / `--resume` / `-r` 恢复带有历史对话的会话时，为了不挤占终端视口高度，TUI 会自动跳过点阵 Logo，直接回放历史消息。
2. **对话历史与滚动区（Scrollback / Live Area）**：
   - 用户的提问以 `▶ ` 开头。
   - Agent 的流式响应与定稿内容以 `• ` 或 `● ` 开头。
   - 工具调用结果行显示为 `✓ <tool_name> (<N>ms)` 或 `✗ <tool_name> (<N>ms)`，附带关键参数与 diff 摘要。
   - 系统提示、状态快照与告警以 `⚠`、`🔄`、`🗜` 等前缀展示。
3. **底部输入编辑器（Composer）**：
   - 默认占位提示：`Send a message… (shift+enter for newline)`。
   - 处于 Plan 模式时变为：`describe the task or /exit-plan to leave plan mode`。
   - 支持直接输入文本、`/` 触发命令弹窗、`@` 触发文件补全、`$` 触发技能/插件引用。
4. **双行 HUD 状态栏**：
   - **第 1 行（Identity 行）**：显示当前模型（若发生路由切换或降级，显示 `配置模型 → 实际命中模型`）、当前工作目录及 `git:(branch)` 分支、上下文进度条 `Context █░░ 6%`、累计费用、审批/Vim/权限模式角标及 `Ctrl+C to quit` 提示。
   - **第 2 行（Metrics 行）**：显示本次会话各工具的调用次数统计（如 `✓ Glob ×2 │ ✓ Bash ×1`；无调用时显示 `no tool calls yet`）。
   - **窄屏自适应**：当终端高度 `< 12` 行时隐藏第 2 行，`< 8` 行时隐藏全部 HUD，防止挤压输入框导致渲染异常。

此外，TUI 会自动通过终端 `OSC 0` 序列更新标签页标题为 `ZhuYe · <model> · [<mode>] · git:(<branch>)`，方便在多标签终端中快速辨识工作会话。
