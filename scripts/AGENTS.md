# AGENTS.md — scripts/(构建 / 发版 / 安装脚本)

> **何时读我**:改 `scripts/` 下任何脚本、调整构建打包 / 发版 tag / 安装行为之前,先读本篇。

## 脚本速览(共 11 个脚本)

| 脚本 | 用途 | 关键行为 |
|---|---|---|
| `build.sh` | 跨平台构建 | `--fast`(release-fast)/ `--install` / `--dist`(打包 tar.gz / zip 到 `dist/`)/ `--locked` / `--target=<triple>` 交叉编译(支持 `ZHUYE_CARGO_SUBCMD`、glibc 后缀归一化与按目标三元组派发打包格式/后缀) / `--dry-run`;**打包前校验 submodule 已初始化** |
| `check_workspace_mirror.py` | 镜像校验 | 校验根 `Cargo.toml` 与 `zhuye-agent/Cargo.toml` 的 `[workspace.dependencies]` 及 `[workspace.lints]` 一致性;另核对 `zhuye-*` 别名条目的路径存在性、`package` 字段与裸名条目一致性(2026-12-11 起);支持精确字段锁定的 `TEMPORARY_SECURITY_OVERRIDES` 临时安全补丁豁免(当前为 `wasmtime`/`wasmtime-wasi` `=36.0.24 → =36.0.25`,待上游同步后移除);由 `make check-mirror` 与 CI `preflight` job 调用 |
| `create_tag.sh` | 两段式严谨发版 | `--prepare`(本地终检 + bump/支持 `--allow-current` + CHANGELOG 转正 + `Cargo.lock` 校验 + 推 `main` 可选 `--dispatch` / `--watch`) / `--status`(支持 `--watch`) / `--tag`(校验上游 `zhuye-agent` + 本仓 `ci`/`release` 全绿后原地打 `v*` tag 推送);`--skip-release-drill` / `--dry-run` / `--no-push` / `--yes` / `--full` |
| `workflow.sh` | 零参数交互总控 | 直接运行无参数按编号选日常轻检 / 本地全链路 / Docker 跨平台 / 远端 CI 演练 / 打 Tag / 清缓存并调用以下各脚本(`--once` 执行一次退出;`--all [参数...]` 直接透传给 `verify_all.sh`) |
| `verify_all.sh` | 本地全量顺序测试 | 10 阶段 `static` / `host-rust` / `host-e2e` / `host-pkg` / `linux-x64` / `windows-xwin` / `linux-arm64` / `deps-audit` / `nightly` / `artifacts-verify`,按「从快到慢」逐阶段门禁(子 shell 隔离 + tee 落盘到 `target/verify-all/`,末尾汇总表 + `--from` 续跑命令);flag:`--from` / `--only` / `--skip` / `--ci-only` / `--no-docker` / `--with-linux-arm64` / `--with-audit` / `--clean-after` / `--keep-going` / `--list` / `--dry-run`;自身零 `gh`、零推送、零 tag |
| `release_preflight.sh` | 发版本地终检 | `--fast`(mirror / runner-tests / YAML / fmt) / 默认(加 clippy 与 Windows 交叉 check) / `--full`(加 `make release-check` 与 `dist-dry`);支持 `--docker` / `--docker-full` 联动跨平台容器检查;平时开发无需执行 |
| `docker_ci.sh` | 跨平台 Docker 检验 | 优先复用 `zhuye-agent/docker/` 底座(`--arch amd64\|arm64`、`--mode quick\|full`),在 Kiri 容器内跑本仓 Linux + Windows MSVC 交叉检查 / nextest / `--dist` 打包 / `gc` 清理构建缓存 |
| `ci_dispatch.sh` | 远端 CI 预演触发 | 封装 `gh workflow run` 手动触发 `ci.yml` / `release.yml` 等流水线并支持 `--watch` 盯到结束、`--dry-run` 演练与失败日志摘要 |
| `check_release_ready.py` | 远端与上游校验 | 核对版本、CHANGELOG、父仓锁定的 `zhuye-agent` 指针(已合入上游 `main` 且上游 `CI`/`docs-gate` 通过)及本仓 `ci` / `release` 状态 |
| `git_pre_push_tag_gate.sh` | Tag 推送守卫 | Git `pre-push` 钩子入口(`--install` 安装);普通分支零阻塞放行,仅拦截未通过静态门禁或远端全绿校验的 `v*` tag |
| `install.sh` | 全局安装 | 优先装已有 `target/release/zhuye-cli`(缺失自动构建);默认 `/usr/local/bin`,`--local` → `~/.local/bin`,可 `--install-dir` 自定义 |

`dist/` 产物目录被 gitignore;Makefile 侧入口见根 AGENTS.md 常用命令
(`make dist` / `make dist-dry` / `make install`)。

## 本地契约 / 同步点

- 新增 / 移除脚本或改变既有 flag 语义 → 更新本篇速览表,并核对根 AGENTS.md
  「常用命令」与 README 的构建发布章节是否需要联动。
- 发版链路:先经 `create_tag.sh --prepare` 完成本地终检、版本 bump 与 `CHANGELOG.md` 转正并推 `main` 演练,确认 `create_tag.sh --status` 全绿后再执行 `create_tag.sh --tag` 原地打标;
  只想验证流程用 `--dry-run`,**测试环境不推真 tag**。
- 编排链:`workflow.sh` → `verify_all.sh` → {`release_preflight.sh` / `tests/run_all.sh` /
  `build.sh` / `docker_ci.sh` / `tests/release.py` / `tests/runner.py`}。`verify_all.sh` 只编排
  既有入口、不复制测试逻辑:新增本地门禁时先改对应入口脚本,再在 `verify_all.sh` 的阶段表登记;
  阶段表、描述与 Actions 映射是三张并列的 `case` 表,增删阶段须三处同步。
- `verify_all.sh` 的 `host-rust` 用 CI 同口径(`RUSTFLAGS="-D warnings"` + `CARGO_INCREMENTAL=0` +
  `--locked` + `cargo nextest run --profile ci`),与 `tests/run_all.sh rust`(`cargo test`,无重试)
  是两套口径:前者对齐 CI,后者是日常回路,不要让 `verify_all.sh` 改调后者。

## 注意事项

- 产物命名形如 `zhuye-cli-<version>-<triple>.tar.gz`(见 `dist/` 既有示例),
  压缩格式按平台取 tar.gz / zip,以 `build.sh` 实现为准。
- 验证打包 / 发版命令序列优先用 `--dry-run`(只打印不执行)。

## 禁止事项

- 不新增会隐式改宿主状态的步骤(`npm install` / `cargo install` / 改全局配置),
  确需安装依赖时显式打印并给出退出途径。
- 不绕过 `build.sh --dist` 的 submodule 校验逻辑硬打包。
- `verify_all.sh` 不得调用 `ci_dispatch.sh` / `create_tag.sh` / `check_release_ready.py` 的远端段,
  也不得跑真模型 live(`tests/test_verify_scripts.py` 以脚本文本断言强制);远端演练与打 tag
  仍走 `create_tag.sh` 两段式。脚本须兼容 macOS 自带 Bash 3.2(不用关联数组)。

## 深入阅读

- [CONTRIBUTING.md](../CONTRIBUTING.md)(发布前审查)· `.github/workflows/release.yml`(tag 触发的产物流水线)
