//! `zhuye-cli security` —— cargo audit 安全扫描与防篡改审计链校验。
//!
//! - `security audit`: 转发 `zhuye_integration::security_scan::run_cargo_audit`；
//! - `security audit-verify`: 校验 `audit.jsonl` 的 SHA-256 哈希链完整性（`zhuye_audit::AuditLog::verify_chain`）。

use std::path::PathBuf;

use zhuye_audit::AuditLog;

/// `zhuye-cli security audit [--workspace <path>]`。
pub fn audit(workspace: Option<PathBuf>) -> anyhow::Result<()> {
    println!("ZhuYe security audit");
    println!("======================");
    let report = zhuye_integration::security_scan::run_cargo_audit(workspace.as_deref());
    zhuye_integration::security_scan::print_report(&report);
    Ok(())
}

/// 校验审计日志（`audit.jsonl`）的 SHA-256 防篡改哈希链。
pub fn audit_verify(path: Option<PathBuf>, json_out: bool) -> anyhow::Result<()> {
    let target = match path {
        Some(p) => p,
        None => zhuye_fs::data_dir()
            .ok_or_else(|| anyhow::anyhow!("无法解析用户数据目录，请显式传入 --path"))?
            .join("audit.jsonl"),
    };
    let report = AuditLog::verify_chain(&target)
        .map_err(|e| anyhow::anyhow!("无法读取审计日志 {}: {e}", target.display()))?;
    if json_out {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else if report.verified {
        println!(
            "审计链校验通过：{}\n  总记录: {}（已加签: {}，历史未加签前缀: {}）",
            target.display(),
            report.total_records,
            report.chained_records,
            report.unchained_legacy_records
        );
    } else {
        eprintln!(
            "审计链校验失败：{}\n  首个异常行: {:?}\n  原因: {}",
            target.display(),
            report.first_broken_line,
            report.reason.as_deref().unwrap_or("未知错误")
        );
    }
    if !report.verified {
        anyhow::bail!(
            "审计哈希链已损坏或存在篡改（line {:?}: {}）",
            report.first_broken_line,
            report.reason.as_deref().unwrap_or("校验失败")
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use zhuye_audit::{AuditEntry, AuditKind, AuditOutcome};

    #[test]
    fn cli_audit_verify_passes_valid_and_fails_tampered() {
        let dir = tempfile::tempdir().unwrap();
        let log = AuditLog::open(dir.path()).unwrap();
        log.record(AuditEntry {
            kind: AuditKind::ToolCall,
            subject: "read".into(),
            outcome: AuditOutcome::Executed,
            detail: serde_json::json!({"ok": true}),
        })
        .unwrap();
        assert!(audit_verify(Some(dir.path().to_path_buf()), true).is_ok());

        let file_path = dir.path().join("audit.jsonl");
        let raw = std::fs::read_to_string(&file_path).unwrap();
        std::fs::write(&file_path, raw.replace("read", "tamper")).unwrap();
        assert!(audit_verify(Some(file_path), false).is_err());
    }
}
