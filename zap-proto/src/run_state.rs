// SPDX-License-Identifier: AGPL-3.0-only
//! 站点运行状态三态：`running` / `stopped` / `maintenance`。
//!
//! zapd 保存时归一化、zapexec 渲染 vhost 时再归一化，共用一份别名映射，
//! 避免「面板写 maintenance、执行端当 running」这类跨进程漂移。
//! 老面板只传 `status`（0/1）的场景由 [`run_mode`] 按 enabled 推导。

pub const RUN_RUNNING: &str = "running";
pub const RUN_STOPPED: &str = "stopped";
pub const RUN_MAINTENANCE: &str = "maintenance";

/// 归一化运行状态；不认识的值返回 `None`（保存时据此报错，不猜）。
pub fn normalize_run_state(s: &str) -> Option<&'static str> {
    match s.trim().to_lowercase().as_str() {
        "running" | "start" => Some(RUN_RUNNING),
        "stopped" | "stop" => Some(RUN_STOPPED),
        "maintenance" | "maintain" => Some(RUN_MAINTENANCE),
        _ => None,
    }
}

/// 执行侧用：未知 / 未传的值按 `enabled` 推导，兼容老面板。
pub fn run_mode(mode: Option<&str>, enabled: bool) -> &'static str {
    normalize_run_state(mode.unwrap_or("")).unwrap_or(if enabled {
        RUN_RUNNING
    } else {
        RUN_STOPPED
    })
}

/// run_state → 兼容用的 `status`（stopped 为 0，其余为 1）。
pub fn to_status(state: &str) -> i32 {
    if state == RUN_STOPPED { 0 } else { 1 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_aliases() {
        assert_eq!(normalize_run_state("running").unwrap(), RUN_RUNNING);
        assert_eq!(normalize_run_state(" STOP ").unwrap(), RUN_STOPPED);
        assert_eq!(normalize_run_state("Maintenance").unwrap(), RUN_MAINTENANCE);
        assert!(normalize_run_state("paused").is_none());
    }

    #[test]
    fn legacy_state_falls_back_to_enabled() {
        assert_eq!(run_mode(None, true), RUN_RUNNING);
        assert_eq!(run_mode(None, false), RUN_STOPPED);
        assert_eq!(run_mode(Some("bogus"), false), RUN_STOPPED);
        assert_eq!(run_mode(Some("maintain"), true), RUN_MAINTENANCE);
    }

    #[test]
    fn status_compat_mapping() {
        assert_eq!(to_status(RUN_RUNNING), 1);
        assert_eq!(to_status(RUN_MAINTENANCE), 1);
        assert_eq!(to_status(RUN_STOPPED), 0);
    }
}
