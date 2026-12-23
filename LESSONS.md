<!-- reviewed-through: e09ccb3 (2026-12-23) -->
# Lessons from merged work

每当改代码前先读本篇:近期真实返工告诉我们的规则。条目须绑定真实 commit 证据，严禁编造;
同类教训在 ≥3 个不同日期复发即晋升 `docs/code-standards.md`；能机械判定的优先下沉为自动化守卫测试（Twin Guard）。

## 问题定位与复现

**复现必须复刻 CI 的真实调度/读边界，禁止用本地快机「本地绿」结论关掉 CI 红。**
- `e594dc2`（2026-12-13）：裸 `ESC` 被 crossterm 在同一次 read 内吞成 `Alt+<key>`，本地 0/4 复现、CI 必现；修法是把「Esc + 提示词」强制合并成一次 `os.write` 复刻 CI 读边界才逐字复现（tests/COVERAGE.md D26）。
- `42dfebd`（2026-12-12）：沙箱隔离 HOME 触发 rustup 联网自动安装在 macOS 15.8.3 runner 永久挂起，同代码在其它 runner 全绿。
- 防呆：CI-only 红先构造能合并读边界 / 隔离环境 / 真实负载的复现夹具，再谈修复；本地绿不构成证据。

## 验证与测试

**新守卫 / 回归测试必须先在旧代码或违规样本上打出真实 FAIL（反假绿自证），编译错或 skip 不算。**
- `e594dc2`（2026-12-13）：改回裸 `ESC` → U13/U14/O6b 三条全红后恢复全绿。
- `1cf3156`（2026-12-13）：panic 恢复改手写 ANSI 后，摘掉任一恢复序列即翻红（3 条回归单测变异验证）。
- `42dfebd`（2026-12-12）：摘掉 `RUSTUP_AUTO_INSTALL=0` 兜底即红。
- 防呆：交付前用回退 / 破坏修复的方式自证红，再恢复跑绿；未跑项在提交 body 显式声明。

## 依赖镜像与测试夹具隔离

**受 submodule 镜像约束的依赖禁止被自动化 PR 单边升级；新增默认展示提示须同步核对固定视口用例。**
- `4992c61` / `c0f5ea8`：Dependabot 多次触发受镜像约束的依赖（`opentelemetry*` / `quick-xml`）漂移判红，已在 `.github/dependabot.yml` 显式忽略（D28）。
- `219da95`：`wasmtime@36.0.24` 命中 RUSTSEC 后需根清单先升 `=36.0.25` 并以 `TEMPORARY_SECURITY_OVERRIDES` 精确字段锁定，待上游同步后移除豁免（D32）。
- `2eddc68`：新增 `HookFinished` Notice 展示后，默认启用的 `plan_completion` Stop hook 将 T3 关键行顶出 34 行视口；修法是在测试沙箱隔离配置而非关闭产品默认契约（D31）。
