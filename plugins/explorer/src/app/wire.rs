use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::ui::Order;

pub const READY: &str = "ready";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "order", rename_all = "snake_case")]
pub enum Wire {
    Open {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path: Option<PathBuf>,
        asked_ms: u64,
    },
    Theme {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        native: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        accent: Option<String>,
    },
    Reload,
    Retire,
}

impl Wire {
    pub fn line(&self) -> String {
        let mut line = serde_json::to_string(self).unwrap_or_default();
        line.push('\n');
        line
    }

    pub fn theme(line: &str) -> Option<Self> {
        let (native, accent) = qol_plugin_daemon::daemon::theme_override_args(line)?;
        Some(Self::Theme {
            native: native.map(str::to_string),
            accent: accent.map(str::to_string),
        })
    }
}

pub fn order(line: &str, now_ms: u64, now: Instant) -> Option<Order> {
    let order = match serde_json::from_str(line).ok()? {
        Wire::Open { path, asked_ms } => Order::Open {
            path,
            asked: now
                .checked_sub(Duration::from_millis(now_ms.saturating_sub(asked_ms)))
                .unwrap_or(now),
        },
        Wire::Theme { native, accent } => Order::Theme { native, accent },
        Wire::Reload => Order::Reload,
        Wire::Retire => Order::Retire,
    };
    Some(order)
}

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| {
            u64::try_from(since.as_millis()).unwrap_or(u64::MAX)
        })
}
