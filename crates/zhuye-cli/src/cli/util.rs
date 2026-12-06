//! CLI 子命令共享文本截断与测试 HOME 串行锁辅助（避免多模块重复实现）。

/// 按 UTF-8 字符边界截断到 `max_chars`，超出追加 `…`。
pub(crate) fn truncate_chars(s: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    if s.chars().count() <= max_chars {
        return s.to_string();
    }
    let mut out = String::new();
    for (count, c) in s.chars().enumerate() {
        if count >= max_chars.saturating_sub(1) {
            out.push('…');
            break;
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
pub(crate) mod test_home {
    use std::path::Path;
    use std::sync::{Mutex, MutexGuard};

    static HOME_LOCK: Mutex<()> = Mutex::new(());

    /// 获取全局 HOME 锁并重定向 `HOME`（同时清 `ZHUYE_HOME` 防宿主环境干扰）。
    pub(crate) fn lock_home(home: &Path) -> MutexGuard<'static, ()> {
        let guard = HOME_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        set_home(home);
        guard
    }

    /// 在已持有 `HOME_LOCK` 时重设 `HOME`（用于 async `.await` 跨边界后重新校准）。
    pub(crate) fn set_home(home: &Path) {
        // SAFETY: 调用方已通过 `lock_home` 串行化全部 HOME 修改测试。
        unsafe {
            std::env::set_var("HOME", home);
            std::env::remove_var("ZHUYE_HOME");
        }
    }
}
