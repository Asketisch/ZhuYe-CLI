# ── ZhuYe-CLI Makefile ──────────────────────────────────────────
# 终端 TUI 独立仓库 —— ZhuYe 核心 crate 通过 submodule 复用。
.PHONY: build run test test-fast test-suite test-suite-fast test-e2e-gateway test-suite-live coverage-audit release-check check check-fast check-mirror watch clean gc gc-deep dist dist-dry install release help

BINARY_NAME := zhuye-cli

# 产物根目录:默认 target/;若外部设置了 CARGO_TARGET_DIR 则跟随它
# (cargo 把产物写到 CARGO_TARGET_DIR,清理必须跟到同一个地方)。
# 命令行可覆盖:make gc TARGET_DIR=/path/to/target GC_DAYS=1
TARGET_DIR ?= $(or $(CARGO_TARGET_DIR),target)
GC_DAYS ?= 7

## build: Compile the TUI in release mode
build:
	cargo build --release -p zhuye-cli

## run: Build and launch the TUI directly
run: build
	./target/release/$(BINARY_NAME)

## install: Build + install to /usr/local/bin (or ~/.local/bin with --local)
install:
	./scripts/install.sh

## dist: 构建并打包当前平台分发包(tar.gz/zip)到 dist/
dist:
	./scripts/build.sh --dist

## dist-dry: 预览 dist 打包命令(不实际执行)
dist-dry:
	./scripts/build.sh --dist --dry-run

## release: 完整 release 构建(LTO,小体积),不打包
release:
	./scripts/build.sh

## test: Run all tests (cargo test)
test:
	cargo test --workspace

## test-fast: Run all tests via nextest(需 cargo-nextest)
test-fast:
	cargo nextest run --workspace

## test-suite: 跑全功能测试套件(能力覆盖层 + Rust 侧 + 覆盖自审)
test-suite:
	./tests/run_all.sh

## test-suite-fast: 只跑能力覆盖层(跳过 cargo test/clippy/fmt/doc)
test-suite-fast:
	./tests/run_all.sh functional

## test-e2e-gateway: 真实 HTTP/SSE 全链路网关门禁(本地假 provider,零 token)
test-e2e-gateway:
	./tests/run_all.sh e2e-gateway

## test-suite-live: live 端到端(需真实 LLM)
test-suite-live:
	./tests/run_all.sh live

## coverage-audit: 覆盖自审(先编 release 二进制以导出权威 JSON 注册表,再与测试矩阵双向差集核对)
coverage-audit:
	cargo build --release -p zhuye-cli --quiet --locked
	python3 tests/tools/coverage_audit.py --strict

## release-check: 发布前全量审查(编译面 + 能力覆盖层 + 全链路网关 + 覆盖自审)
release-check:
	./tests/run_all.sh
	./tests/run_all.sh e2e-gateway
	python3 tests/tools/coverage_audit.py --strict

## check: Compile check 全 workspace(类型检查,不链接)
check:
	cargo check --workspace

## check-fast: 快速类型检查单个 crate(示例:make check-fast C=zhuye-cli)
check-fast:
	cargo check -p $(C)

## check-mirror: 校验根 Cargo.toml 与 zhuye-agent submodule 镜像依赖及 lints 一致性
check-mirror:
	python3 scripts/check_workspace_mirror.py

## watch: 文件变更自动 check(需先 cargo install cargo-watch)
watch:
	cargo watch -x check

## clean: Remove build artifacts
clean:
	cargo clean

## gc: 清 cargo 不会自动 GC 的中间产物(低痛感,不触发热代码重编,适配 Cargo 1.100)。
##
## 清理面覆盖整个产物根:
##   $(TARGET_DIR)/*/incremental 及交叉子目录 —— release-fast 产生
##   $(TARGET_DIR)/llvm-cov-target / examples / tmp
##   $(TARGET_DIR)/*/build/<crate>/<hash>/ —— Cargo 1.100+ 中超过 $(GC_DAYS) 天的过期单元
## 日常开发循环使用。
gc:
	rm -rf $(TARGET_DIR)/*/incremental $(TARGET_DIR)/*/*/incremental
	rm -rf $(TARGET_DIR)/llvm-cov-target $(TARGET_DIR)/*/examples $(TARGET_DIR)/*/*/examples $(TARGET_DIR)/tmp
	@for d in $(TARGET_DIR)/*/build $(TARGET_DIR)/*/*/build; do \
		if [ -d "$$d" ]; then \
			find "$$d" -mindepth 2 -maxdepth 2 -type d -mtime +$(GC_DAYS) -exec rm -rf {} + 2>/dev/null || true; \
			find "$$d" -mindepth 1 -maxdepth 1 -type d -exec rmdir {} + 2>/dev/null || true; \
		fi; \
	done
	@echo "✅ removed $(TARGET_DIR)/**/incremental + build units older than $(GC_DAYS)d"

## gc-deep: 深清理,仅在磁盘告警时使用(适配 Cargo 1.100 build/ 与旧版 deps/)。
##
## 在 gc 之外再清全部 build/、deps/ 与 .fingerprint(配合全局 sccache 可快速回填)。
gc-deep: gc
	rm -rf $(TARGET_DIR)/*/build $(TARGET_DIR)/*/*/build
	rm -rf $(TARGET_DIR)/*/deps $(TARGET_DIR)/*/*/deps
	rm -rf $(TARGET_DIR)/*/.fingerprint $(TARGET_DIR)/*/*/.fingerprint
	@echo "✅ removed $(TARGET_DIR)/**/{build,deps,.fingerprint}(配合全局 sccache 可快速回填)"

## help: Show this message
help:
	@echo "Available targets:"
	@echo "  build         - Compile TUI in release mode"
	@echo "  run           - Build and launch TUI"
	@echo "  install       - Build + install to PATH"
	@echo "  dist          - 构建并打包当前平台分发包(tar.gz/zip)到 dist/"
	@echo "  dist-dry      - 预览 dist 打包命令(不实际执行)"
	@echo "  release       - 完整 release 构建(LTO,小体积)"
	@echo "  test          - cargo test (全量兼容)"
	@echo "  test-fast     - nextest 加速跑全部测试"
	@echo "  test-suite    - 全功能测试套件(能力覆盖层 + Rust 侧 + 覆盖自审)"
	@echo "  test-suite-fast - 只跑能力覆盖层(跳过 cargo 编译面)"
	@echo "  test-e2e-gateway - 真实 HTTP/SSE 全链路网关门禁(本地假 provider,零 token)"
	@echo "  test-suite-live - live 端到端(需真实 LLM)"
	@echo "  coverage-audit - 覆盖自审(slash 命令 × 测试矩阵的差集核对)"
	@echo "  release-check  - 发布前全量审查(编译面 + 能力覆盖层 + 覆盖自审)"
	@echo "  check         - cargo check 全 workspace"
	@echo "  check-fast    - cargo check 单 crate:make check-fast C=<crate>"
	@echo "  check-mirror  - 校验根 Cargo.toml 与 submodule 镜像一致性"
	@echo "  watch         - 文件变更自动 check"
	@echo "  clean         - Remove all build artifacts"
	@echo "  gc            - 清 incremental/llvm-cov/examples 与过期构建单元(默认 >7 天)"
	@echo "  gc-deep       - 同 gc,再清 build/deps/.fingerprint(配合全局 sccache 可快速回填)"
