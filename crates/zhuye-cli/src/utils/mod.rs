//! `utils_*` 辅助函数族的归组目录(restructure 批 1)。
//!
//! 原为 src 根平铺的 `utils_*.rs`；全部引用已迁至 `crate::utils::<name>` 并清除 `lib.rs` 垫片。

pub mod absolute_path;
pub mod approval_presets;
pub mod cli;
pub mod elapsed;
pub mod fuzzy_match;
pub mod path_uri;
pub mod plugins;
pub mod sandbox_summary;
pub mod sleep_inhibitor;
pub mod string;
