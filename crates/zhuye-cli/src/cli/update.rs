//! `zhuye-cli update` —— 打印当前版本与升级说明（离线不联网）。

/// 打印本地版本与推荐升级方式。
pub fn run(check_only: bool) -> anyhow::Result<()> {
    let version = env!("CARGO_PKG_VERSION");
    println!("zhuye-cli v{version}");
    if check_only {
        println!("(check-only flag reserved for GitHub release API; prints local hint)");
    }
    println!();
    println!("Upgrade options:");
    println!("  cargo install --git https://github.com/Asketisch/ZhuYe-CLI zhuye-cli");
    println!("  Or download a release: https://github.com/Asketisch/ZhuYe-CLI/releases/latest");
    println!();
    println!("Or build from source:");
    println!("  cargo build --release -p zhuye-cli && ./scripts/install.sh");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn update_runs_without_error() {
        assert!(run(false).is_ok());
        assert!(run(true).is_ok());
    }
}
