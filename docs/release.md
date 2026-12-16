# 发版流程

<p align="center">  <b>中文</b> · <a href="release.en.md">English</a>  </p>

> 从发版前审查到 tag、打包、安装的完整链路。开发与测试环境见
> [development.md](development.md);变更记录约定见下文第 2 节。

## 1. 发版前审查

发版前跑一次全量审查,覆盖**编译面 + 行为面 + 全链路网关 + 覆盖自审**:

```bash
make release-check
```

它依次执行:

1. `./tests/run_all.sh` —— Rust 编译面(`cargo test` / `clippy -D warnings` /
   `fmt` / `doc`)+ 能力覆盖层(真二进制 + pty 的行为断言 + CLI 参数矩阵);
2. `./tests/run_all.sh e2e-gateway` —— 真实 HTTP/SSE 全链路网关门禁(本地假
   provider,8 组 20 场景,零 token);
3. `tests/tools/coverage_audit.py --strict` —— 确认「声明的 slash 命令」
   全部有行为级用例。

三者任一失败即**不应发版**。审查与打包是两步:先 `make release-check`,
再打包。

需要连跨平台与 Nightly 一起过一遍时,用本地全量顺序测试
`./scripts/verify_all.sh`(或 `make verify-all`):它按「从快到慢」依次跑静态门禁、
CI 同口径的宿主编译面、真二进制功能覆盖与网关门禁、本机打包与产物审查、
Docker Linux / Windows 交叉检验、离线 Nightly(性能 / 长稳 / 版本差分),最后
校验归档摘要并确认工作区未被污染。任一阶段失败即停并给出 `--from` 续跑命令,
日志写 `target/verify-all/`。它**不触发 GitHub Actions、不推 tag** —— 远端演练
与打 tag 仍按下文第 3 节走两段式流程。`./scripts/verify_all.sh --list` 列出全部
阶段与设计性排除项;`--dry-run` 只预览命令,`--ci-only` 只对齐 CI(跳过重打包与
Nightly),`--no-docker` 跳过容器阶段。

## 2. CHANGELOG 约定(受脚本机械解析,格式勿改)

`CHANGELOG.md` 采用 Keep a Changelog 框架,正文中文:

- 未发布变更写在 `## [Unreleased]` 小节下;
- 版本头格式固定为 `## [x.y.z] — YYYY-MM-DD`(em dash 分隔);
- 空小节占位符固定为 `(无)`;
- 发版时 `create_tag.sh` 会把 `[Unreleased]` 的内容**转正**为新版本小节
   —— 该脚本按上述标记**机械解析** `CHANGELOG.md`,改动标题语言、版本头
   格式或占位符会直接打断发版流程。

## 3. 两段式严谨打 tag(`./scripts/create_tag.sh`)

平时开发无需重编译;发版采用「先推 `main` 演练、同 SHA 全绿后再原地打 tag」两段式流程:

```bash
# 阶段一:本地终检 + 版本 bump + CHANGELOG 转正 + 推 main + 触发 release.yml 演练(不打 tag)
./scripts/create_tag.sh --prepare --dispatch
# 仅做全量审查找 --full;纯预览加 --dry-run

# 查看当前 HEAD 在远端 ci + release 的全绿状态
./scripts/create_tag.sh --status

# 阶段二:确认远端 ci 与 release 均全绿后,在当前 HEAD 原地打 tag 并推送正式发布
./scripts/create_tag.sh --tag
```

- 通过 `./scripts/git_pre_push_tag_gate.sh --install` 安装的 `pre-push` 钩子对日常分支推送零阻塞,仅在推送 `v*` tag 时拦截校验;
- 同步核对父仓锁定的 `zhuye-agent` submodule 指针已合入上游跟踪分支且上游 `CI` / `docs-gate` 已通过;
- 若仓库当前 `Cargo.toml` 版本尚未打 tag 且 `CHANGELOG.md` 尚未转正(例如待转正当前版本),可直接传 `./scripts/create_tag.sh --prepare <cur> --dispatch`(或 `--allow-current`);
- 仅涉及纯 TUI 小改时可传 `--skip-release-drill` 凭 `ci` + 上游校验直接打 tag;涉及跨平台构建/submodule 升级时保留 `release.yml` 演练;
- 版本 bump 与 CHANGELOG 转正由 `--prepare` 同一次提交完成;
- 推送 `v*` tag 触发 `.github/workflows/release.yml` 正式发布;
- **测试环境不推真 tag**。

## 4. 打包与安装

`./scripts/build.sh`(跨平台构建):

- `--fast`:release-fast profile(无 LTO,增量编译快);
- `--dist`:构建 + 打包当前平台分发包(tar.gz / zip)到 `dist/`(该目录被
  gitignore;打包前校验 submodule 已初始化);
- `--target=<triple>`:交叉编译;`--install`:构建后安装;`--dry-run`:预览。
- 产物命名形如 `zhuye-cli-<version>-<triple>.tar.gz`。

`./scripts/install.sh`(全局安装):

- 优先安装已有 `target/release/zhuye-cli`(缺失自动构建);
- 默认 `/usr/local/bin`;`--local` → `~/.local/bin`;`--install-dir` 自定义。

## 5. 发布流水线(release.yml)

CI(`.github/workflows/release.yml`)仅在 `v*` tag 时于 macOS / Linux /
Windows 并行构建分发包,需递归 checkout submodule。发布用的是
`build.sh --dist`,它只负责构建与打包,**不含**测试 —— 所以审查必须先于
打 tag 完成。
