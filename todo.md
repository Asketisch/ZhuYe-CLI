# ZhuYe-CLI · 剩余工作清单

> 基线:原建账于 `develop` @ `7257b4b`(F49 收口第二批);现行默认分支为 `main`,
> 覆盖规模与已知缺陷统一以 [tests/COVERAGE.md](tests/COVERAGE.md) 为准。

## 一、F49 诚实标注剩余(主链路已收口,以下是深度增强项)

- [ ] **kitty graphics 完整编解码**:当前 Sixel 渲染为占位实现,kitty 协议编解码未做全。
- [ ] **并行实时双流分屏**:`/split` 已做快照版;子代理运行中的实时双流刷新未做。
- [ ] **看板 / attention zone**:多 agent 看板视图与注意力区域标注未实现。
- [ ] **screen-reader 深度项**:已做 env 开关 + 静态文本降级;完整无障碍语义树未做。

## 二、历史验证记录(已由现行 CI 覆盖)

- [x] `7257b4b` 时期的 `functional 218 / lib 1481 / audit 86` 规模数字已过期;现行门禁、
      nightly quality 与规模口径见 [tests/COVERAGE.md](tests/COVERAGE.md)。

## 三、长期约束(非欠账,持续遵守)

- 嵌套 workspace:核心 crate 不入 `workspace.members`,根 `[workspace.dependencies]`
  需完整声明全部无前缀包名、`zhuye-*` 兼容别名与外部依赖;升级 submodule 后同步补声明并跑 `make check-mirror`。
