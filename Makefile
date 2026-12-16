# ── ZhuYe-CLI Makefile ──────────────────────────────────────────
# 终端 TUI 独立仓库 —— ZhuYe 核心 crate 通过 submodule 复用。
.PHONY: build run run-fast test test-fast test-suite test-suite-fast test-e2e-gateway test-suite-live coverage-audit release-check verify-all check check-fast check-mirror watch clean gc gc-release gc-deep dist dist-dry install release help

BINARY_NAME := zhuye-cli

# 产物根目录:默认 target/;若外部设置了 CARGO_TARGET_DIR 则跟随它
# (cargo 把产物写到 CARGO_TARGET_DIR,清理必须跟到同一个地方)。
# 命令行可覆盖:make gc TARGET_DIR=/path/to/target GC_DAYS=1
TARGET_DIR ?= $(or $(CARGO_TARGET_DIR),target)
# build/<crate>/<hash>/ 单元的保留天数(按目录修改时间;find 的 -mtime 按整天截断,
# GC_DAYS=0 实际清的是 1 天前的单元)。
GC_DAYS ?= 7
# 增量目录(incremental/<crate>-<hash>/)总量上限,单位 MB:超出后按单元目录的修改时间
# 从旧到新淘汰。上限只看总量,与单元个数、哈希变化留下的孤儿数量无关 —— 这是
# 「增量编译不无界涨盘」的硬保证;代价是被淘汰的单元下次构建全量重编一次。
# 本机实测稳态 1.6 GB / 14 个单元(rustc 每单元保留 2 个 session),故默认取 2000。
# 预算更紧时可在 clippy 调用处设 CARGO_INCREMENTAL=0,省约 0.65 GB,代价是 clippy 回到约 10 秒。
GC_INC_MAX_MB ?= 2000
# 1 = 只打印将删除的路径,不实际删除(预览清理面):make gc DRY_RUN=1
DRY_RUN ?= 0
GC_RM := $(if $(filter 1 true yes,$(DRY_RUN)),echo "[dry-run] rm -rf",rm -rf)
# GC_SKIP:DRY_RUN=1 时为 no-op 前缀 `:`,正常为空 —— 给不走 $(GC_RM) 的删除动作用。
GC_SKIP := $(if $(filter 1 true yes,$(DRY_RUN)),:)
# 能力覆盖层被测二进制的构建 profile,跟随 tests/lib.sh 的 ZHUYE_TEST_PROFILE(默认 release)。
TEST_PROFILE ?= $(or $(ZHUYE_TEST_PROFILE),release)

## build: Compile the TUI in release mode
build:
	cargo build --release -p zhuye-cli

## run: Build and launch the TUI directly
run: build
	./target/release/$(BINARY_NAME)

## run-fast: 用 release-fast profile 构建并启动(无 LTO、仅自有 crate 增量,本地迭代用)
run-fast:
	./scripts/build.sh --fast
	./target/release-fast/$(BINARY_NAME)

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

## coverage-audit: 覆盖自审(先编被测二进制以导出权威 JSON 注册表,再与测试矩阵双向差集核对)
## profile 跟随 ZHUYE_TEST_PROFILE(默认 release);设成 release-fast 可把本地回路换成快构建。
coverage-audit:
	cargo build --profile $(TEST_PROFILE) -p zhuye-cli --quiet --locked
	ZHUYE_CLI_BIN=$(CURDIR)/target/$(TEST_PROFILE)/$(BINARY_NAME) python3 tests/tools/coverage_audit.py --strict

## release-check: 发布前全量审查(编译面 + 能力覆盖层 + 全链路网关 + 覆盖自审)
## 显式钉死 ZHUYE_TEST_PROFILE=release:发布门禁必须跑发布同款 fat-LTO 产物,
## 不受调用方环境里为日常回路设置的 release-fast 影响。
release-check:
	ZHUYE_TEST_PROFILE=release ./tests/run_all.sh
	ZHUYE_TEST_PROFILE=release ./tests/run_all.sh e2e-gateway
	ZHUYE_TEST_PROFILE=release python3 tests/tools/coverage_audit.py --strict

## verify-all: 本地全量顺序测试(除触发 GitHub Actions 之外的全链路:静态 → 宿主编译/功能/打包 → Docker → Nightly → 产物校验)
## 不触发 Actions、不推 tag;参数经 ARGS 透传,如 make verify-all ARGS="--dry-run" / ARGS="--ci-only" / ARGS="--no-docker"
verify-all:
	./scripts/verify_all.sh $(ARGS)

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
##   $(TARGET_DIR)/*/incremental 及交叉子目录 —— 按总量上限 LRU 淘汰:单元目录按修改
##     时间从新到旧累加体积,累计超过 $(GC_INC_MAX_MB) MB 的部分才删。最近使用的增量
##     单元留着,日常改码后的下次构建仍是增量;哈希变化留下的孤儿单元最旧,最先淘汰。
##   $(TARGET_DIR)/llvm-cov-target / examples / tmp
##   $(TARGET_DIR)/*/build/<crate>/<hash>/ —— Cargo 1.100+ 中超过 $(GC_DAYS) 天的过期单元
## 预览清理面:make gc DRY_RUN=1。日常开发循环使用。
gc:
	@for d in $(TARGET_DIR)/*/incremental $(TARGET_DIR)/*/*/incremental; do \
		if [ -d "$$d" ]; then \
			used=0; \
			for u in $$(ls -dt "$$d"/*/ 2>/dev/null); do \
				used=$$((used + $$(du -sk "$$u" | cut -f1))); \
				if [ "$$used" -gt $$(( $(GC_INC_MAX_MB) * 1024 )) ]; then $(GC_RM) "$$u"; fi; \
			done; \
			$(GC_SKIP) rmdir "$$d" 2>/dev/null || true; \
		fi; \
	done
	$(GC_RM) $(TARGET_DIR)/llvm-cov-target $(TARGET_DIR)/*/examples $(TARGET_DIR)/*/*/examples $(TARGET_DIR)/tmp
	@for d in $(TARGET_DIR)/*/build $(TARGET_DIR)/*/*/build; do \
		if [ -d "$$d" ]; then \
			find "$$d" -mindepth 2 -maxdepth 2 -type d -mtime +$(GC_DAYS) -exec $(GC_RM) {} + 2>/dev/null || true; \
			$(GC_SKIP) find "$$d" -mindepth 1 -maxdepth 1 -type d -exec rmdir {} + 2>/dev/null || true; \
		fi; \
	done
	@echo "✅ gc:incremental 压到 $(GC_INC_MAX_MB)MB 以内(LRU)+ build units older than $(GC_DAYS)d + llvm-cov-target/examples/tmp"

## gc-release: 只清 release / release-fast 的构建单元(保留最终二进制与 dev 热缓存)。
##
## 磁盘告警但不想毁掉日常改码热缓存时的中间档:下次 release 构建回到冷构建
## (配合全局 sccache 可快速回填),dev 的 incremental 与 build 单元不受影响。
gc-release:
	$(GC_RM) $(TARGET_DIR)/release/build $(TARGET_DIR)/release-fast/build
	$(GC_RM) $(TARGET_DIR)/*/release/build $(TARGET_DIR)/*/release-fast/build
	@echo "✅ removed $(TARGET_DIR)/**/{release,release-fast}/build(保留最终二进制;配合全局 sccache 可快速回填)"

## gc-deep: 深清理,仅在磁盘告警时使用(适配 Cargo 1.100 build/ 与旧版 deps/)。
##
## 在 gc 之外再清全部 incremental 与 build/、deps/、.fingerprint(下次构建接近冷构建,
## 配合全局 sccache 可快速回填)。
gc-deep: gc
	$(GC_RM) $(TARGET_DIR)/*/incremental $(TARGET_DIR)/*/*/incremental
	$(GC_RM) $(TARGET_DIR)/*/build $(TARGET_DIR)/*/*/build
	$(GC_RM) $(TARGET_DIR)/*/deps $(TARGET_DIR)/*/*/deps
	$(GC_RM) $(TARGET_DIR)/*/.fingerprint $(TARGET_DIR)/*/*/.fingerprint
	@echo "✅ removed $(TARGET_DIR)/**/{incremental,build,deps,.fingerprint}(配合全局 sccache 可快速回填)"

## help: Show this message
help:
	@echo "Available targets:"
	@echo "  build         - Compile TUI in release mode"
	@echo "  run           - Build and launch TUI"
	@echo "  run-fast      - 用 release-fast profile 构建并启动(本地迭代)"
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
	@echo "  verify-all     - 本地全量顺序测试(不触发 GitHub Actions;参数经 ARGS 透传,如 ARGS=\"--dry-run\")"
	@echo "  check         - cargo check 全 workspace"
	@echo "  check-fast    - cargo check 单 crate:make check-fast C=<crate>"
	@echo "  check-mirror  - 校验根 Cargo.toml 与 submodule 镜像一致性"
	@echo "  watch         - 文件变更自动 check"
	@echo "  clean         - Remove all build artifacts"
	@echo "  gc            - 增量目录按总量上限 LRU 淘汰(默认 2000MB)+ 清 llvm-cov/examples 与过期构建单元(默认 >7 天)"
	@echo "  gc-release    - 只清 release/release-fast 的构建单元(保留最终二进制与 dev 热缓存)"
	@echo "  gc-deep       - 同 gc,再清 incremental/build/deps/.fingerprint(配合全局 sccache 可快速回填)"
