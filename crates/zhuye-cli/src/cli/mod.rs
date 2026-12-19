//! `zhuye-cli` headless 子命令族 —— 与核心子模块 CLI 能力全量对等。
//!
//! zhuye-cli 顶层二进制（`src/bin/main.rs`）默认启动交互式 TUI；带子命令时走
//! headless 路径（不初始化终端 / `tui_core`，执行完即退出）。

pub mod capabilities;
pub mod config;
pub mod discussion;
pub mod doctor;
pub mod eval;
pub mod hooks;
pub mod init;
pub mod login;
pub mod lsp;
pub mod mcp;
pub mod mcp_serve;
pub mod models;
pub mod pipeline;
pub mod plugin;
pub mod preference;
pub mod secrets;
pub mod security;
pub mod session;
pub mod task;
pub mod traces;
pub mod update;
pub mod util;
pub mod workspace;
