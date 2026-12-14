# tests/ —— ZhuYe-CLI 全功能测试套件

本目录是仓库的**统一测试入口**,覆盖 TUI 表现层的全部对外功能:
启动与渲染(含全屏模式)、87 条 slash 命令、11 个弹层、对话轮次、
键盘交互、渲染与视觉、审批 / AskUser 工作流、容错与信号、会话持久化、
headless CLI,以及 Rust 编译面。

全程**离线**(`ZHUYE_MODEL=mock/mock-1`,零网络、零 API key)+
**隔离 HOME**(mktemp,不污染真实 `~/.zhuye`)。

## 快速开始

```bash
./tests/run_all.sh              # 全部(能力覆盖层 + Rust 侧 + 覆盖自审)
./tests/run_all.sh functional   # 能力覆盖层(CI 用):pty 行为断言 + CLI 参数矩阵
./tests/run_all.sh rust         # Rust 侧(cargo test/clippy/fmt/doc + CLI 参数矩阵)
./tests/run_all.sh audit        # 覆盖自审(slash 命令 × 测试矩阵的差集核对)
./tests/run_all.sh e2e-gateway  # 真实 HTTP/SSE 全链路网关门禁(本地假 provider,8 组 21 场景,零 token)
./tests/run_all.sh live         # live 端到端(需真实 LLM,默认 SKIP)
```

前置:`cargo build --release -p zhuye-cli`(入口脚本每次自动增量校验二进制
与源码对齐,`--locked`,旧产物冒充新行为的假绿通道已封死;构建 profile 跟随
`ZHUYE_TEST_PROFILE`,可选 release-fast)、
Python 3 + pytest + pyte(`pip install pytest pyte`)、Node 不需要。
缺 pytest / pyte 时能力覆盖层报告基础设施错误(退出码 2),不算通过。

Makefile 快捷方式:

```bash
make test-suite        # = ./tests/run_all.sh
make test-suite-fast   # = ./tests/run_all.sh functional(跳过 cargo 编译面)
make coverage-audit    # = 覆盖自审(有未覆盖命令即失败)
```

## 三层分工

> 分层的理由:本仓是**表现层**,对外只有一个二进制(`zhuye-cli`),
> 但它有两类完全不同的测试对象 —— **屏幕上的像素** 与 **命令行的输出**。
> 所以分三层,各测各的,不互相顶替。

| 层 | 位置 | 测什么 | 规模 |
|------|------|--------|--------|
| **能力覆盖层**(主) | `functional/` | **真二进制 + pty 上的行为**:渲染出的文字、按键路由、落盘的文件 | 250 条(收集;差分场景 4 条默认 SKIP) |
| **覆盖自审层** | `tools/coverage_audit.py` | 「声明了什么」×「测了什么」的**机械差集** | 4 条门禁 |
| **CLI 参数面** | `rust/*.sh` | 子命令的**参数矩阵**与输出契约(bash) | 130 断言 |
| **构建工具面** | `rust/build_tooling.sh` | Makefile 清理目标的**语义**(清什么 / 不清什么)、增量范围契约、被测 profile 开关 | 58 断言 |
| Rust 编译面 | `rust/workspace_tests.sh` | `cargo test` / `clippy -D warnings` / `fmt` / `doc` | 既有基线 |

**判据**:
- 断言「用户真的看到了什么 / 真的落了什么盘」→ 能力覆盖层;
- 断言「某个 CLI 参数组合的输出契约」→ bash 参数面;
- **新增能力断言只落能力覆盖层一处**。

## 目录结构

| 路径 | 内容 |
|------|------|
| `lib.sh` | 公共助手:隔离环境、mock provider、断言、用例统计 |
| `run_all.sh` | 统一入口(套件编排) |
| `COVERAGE.md` | **功能覆盖矩阵**:能力 × 覆盖层映射、已知缺陷、未覆盖清单 |
| `functional/` | 能力覆盖层(主) |
| `functional/tui_pty.py` | pty 会话设施(pyte 屏幕快照 + 原始字节流 + 等待/超时) |
| `functional/conftest.py` | pytest fixture:隔离 HOME、mock 脚本、TUI 会话工厂 |
| `functional/test_boot.py` | B 组:启动 / 渲染锚点 / 退出生命周期 / 全屏模式 |
| `functional/test_slash.py` | S 组:**slash 命令全量矩阵**(87 条,数据驱动) |
| `functional/test_overlay.py` | O 组:弹层 / 浮层 / 选择器 + 未接线弹层与鼠标的反向门禁 |
| `functional/test_turn.py` | T 组:对话轮次 / 流式 / 工具调用 / 统计 |
| `functional/test_session.py` | P 组:会话持久化 / 恢复 / fork / plan 落盘 |
| `functional/test_cli.py` | C 组:headless CLI 的**语义**断言 |
| `functional/test_keys.py` | K 组:键盘交互(权限循环 / 历史召回 / 外部编辑器 / 复制 / 多行 / vim) |
| `functional/test_render.py` | V 组:渲染与视觉(宽字符 / 折行 / markdown / 主题 / resize / 小窗) |
| `functional/test_flow.py` | W 组:工作流与容错(审批 / AskUser / loop / 恢复边界 / 坏输入 / 信号) |
| `functional/test_differential.py` | D 组:TUI 版本差分(rollout/副作用/屏幕标记/panic;真实差分需两个二进制,条件任务) |
| `functional/test_coverage_audit.py` | 覆盖自审门禁(新增命令忘了加用例 → 失败) |
| `rust/run.sh` | Rust 侧总入口 |
| `rust/workspace_tests.sh` | `cargo test` + `clippy` + `fmt` + `doc` |
| `rust/cli_core.sh` | 顶层 CLI 参数矩阵(--help / --version / --cwd / 分派) |
| `rust/cli_modules.sh` | `session` / `traces` 参数矩阵与输出契约 |
| `rust/build_tooling.sh` | 构建工具面:Makefile 清理目标 `gc` / `gc-release` / `gc-deep` 的语义、增量范围与 profile 开关 |
| `tools/coverage_audit.py` | 覆盖自审工具(可独立运行,出报告) |
| `tools/probe_slash_commands.py` | slash 命令运行时行为**探针**(产出真值表,不判定) |
| `e2e_gateway/run.sh` | 真实 HTTP/SSE 全链路网关门禁入口(调 `ZHUYE_E2E_GATEWAY=1 bash tests/live/cli_e2e.sh`) |
| `live/` | live 端到端(真实 LLM 演练)与双轨场景化全链路套件(`cli_e2e.sh` 8 组 21 场景) |

## 设计要点

- **真二进制 + pty**:能力覆盖层起真实 `zhuye-cli` 进程,用 `pyte`
  维护屏幕快照,断言**屏幕上真实出现的文字**。不 mock 渲染层 ——
  接线错误(事件没接到 UI、命令没注册、文件没落)在单元测试里看不见。
- **屏幕断言带超时**:所有「等待某段文字出现」的断言都有墙钟上限
  (默认 30s),回归时**断言失败**并回显屏幕尾部与原始输出,而不是
  拖死整个套件。
- **mock provider 的语义**:`ZHUYE_MOCK_SCRIPT` 是 JSONL,**每次模型
  调用消费一行**;脚本耗尽回退 `Hello from mock LLM!`。一次用户提交
  会被引擎调用模型多次(实测 4 次),所以落盘的 assistant 消息是
  **最后一轮**的回复 —— 断言不要写死脚本行与消息的对应关系。
- **隔离 HOME**:每个用例一份 `mktemp` HOME + 独立 cwd,用例结束自动
  删除。`~/.zhuye/config.toml` 预写为空配置(显式成立,不依赖宿主机
  残留配置)。
- **覆盖自审是门禁**:`tools/coverage_audit.py` 从 Rust 源码解析出
  `SlashCommand` 枚举 + legacy 通道白名单 + 实现臂,与
  `test_slash.py` 的矩阵做差集。**新增一条 slash 命令却忘了加用例,
  CI 直接红。** 探针工具 `probe_slash_commands.py` 可随时重跑以刷新
  真值表。

## 与 submodule 的关系

本套件的结构与判据对齐 submodule `zhuye-agent/tests/`
(统一入口 / 分层 / 覆盖矩阵 / 已知缺陷清单),但覆盖对象不同:

| | submodule `zhuye-agent/tests/` | 本仓 `tests/` |
|---|---|---|
| 测什么 | agent 基座的 headless `zhuye serve` | 终端 TUI 的表现层 |
| 怎么驱动 | 原始 JSONL wire(`subprocess` + `json`) | pty + pyte 屏幕快照 |
| 客户端 SDK | Python / TS 两套绑定层 | 无(本仓不提供 SDK) |
| 覆盖面 | 17 个子命令 + 19 Op + 工具 + 编排 | 87 条 slash + 11 弹层 + 轮次 + 按键 + 渲染 + 审批/AskUser + 容错 + 持久化 + CLI |

## 相关文档

- [`COVERAGE.md`](COVERAGE.md) —— 功能覆盖矩阵、已知产品限制、已知缺陷、未覆盖清单
- [`../AGENTS.md`](../AGENTS.md) —— 项目架构与关键约束
- [`../CONTRIBUTING.md`](../CONTRIBUTING.md) —— 提交前检查与 submodule 工作流

## 统一测试调度器(PLAN.md §1.4 接口)

`runner.py` 是跨平台(Python 3.10+,仅标准库)任务调度入口,把 PLAN.md
第 3 章任务 ID(`tui.*`)映射到本仓既有套件(functional / rust / audit / live):

```bash
python3 tests/runner.py list                     # 任务 / 选集 / 用例索引
python3 tests/runner.py run --suite pr           # PR 门禁选集
python3 tests/runner.py run --case T-E04         # 按 PLAN 用例 ID 定向
python3 tests/runner.py run --suite smoke --dry-run
```

- 结果语义:`pass / fail / skip / infra_error / timeout / pending(未覆盖)`;
  `coverage: pending` 的任务(ConPTY 专项、性能 / 长稳 / 发布矩阵)是如实登记的
  缺口,报告为未覆盖,不假绿。
- Unix PTY 层是 Linux/macOS 必测任务;Windows 运行 `tui.platform.windows`
  (`python tests/conpty.py`),缺 pywinpty / pyte / release 二进制均报基础设施错误。
- 报告:`.test-runner/report.json` + `junit.xml` + 人类摘要;记录 HEAD 与工作树状态。
- 任务注册表见 `test_registry.py`。
