//! `zhuye-cli capabilities` —— 打印本二进制的协议能力清单。
//!
//! 下游（脚本 / SDK / 调试工具）升级 `zhuye-agent` 后，可直接查询本二进制
//! 支持的线格式变体全集（编译期取自 `zhuye_protocol::wire`，与实际 serde tag
//! 永远一致，不手抄表）。

use serde_json::json;
use zhuye_protocol::wire::{EVENT_MSG_WIRE_NAMES, OP_WIRE_NAMES, ROLLOUT_RECORD_WIRE_NAMES};

/// 三组线格式枚举的「展示名 / wire 名清单」，输出顺序固定。
const GROUPS: [(&str, &[&str]); 3] = [
    ("Op", OP_WIRE_NAMES),
    ("EventMsg", EVENT_MSG_WIRE_NAMES),
    ("RolloutRecord", ROLLOUT_RECORD_WIRE_NAMES),
];

/// 打印能力清单；`json = true` 时输出机器可读 JSON，否则输出人读摘要。
pub fn run(json: bool) -> anyhow::Result<()> {
    if json {
        let document = json!({
            "zhuye_cli_version": env!("CARGO_PKG_VERSION"),
            "protocol_version": zhuye_protocol::PROTOCOL_VERSION,
            "op_count": OP_WIRE_NAMES.len(),
            "ops": OP_WIRE_NAMES,
            "event_count": EVENT_MSG_WIRE_NAMES.len(),
            "events": EVENT_MSG_WIRE_NAMES,
            "rollout_record_count": ROLLOUT_RECORD_WIRE_NAMES.len(),
            "rollout_records": ROLLOUT_RECORD_WIRE_NAMES,
        });
        println!("{}", serde_json::to_string_pretty(&document)?);
        return Ok(());
    }
    println!(
        "zhuye-cli {}  protocol v{}",
        env!("CARGO_PKG_VERSION"),
        zhuye_protocol::PROTOCOL_VERSION
    );
    for (label, names) in GROUPS {
        println!("{:<14} {:>3} 个: {}", label, names.len(), names.join(", "));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capabilities_runs_in_text_and_json_modes() {
        run(false).expect("text mode should succeed");
        run(true).expect("json mode should succeed");
        assert!(!OP_WIRE_NAMES.is_empty());
        assert!(!EVENT_MSG_WIRE_NAMES.is_empty());
        assert!(!ROLLOUT_RECORD_WIRE_NAMES.is_empty());
    }
}
