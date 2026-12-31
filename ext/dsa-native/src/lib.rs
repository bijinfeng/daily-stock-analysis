//! Lightweight NSH bridge for the Rust core. Only plain data and platform-neutral
//! helpers cross into TSX; no Tokio, SQLite or filesystem code is linked here.

use nsh_core::prelude::*;
use std::collections::BTreeMap;

mod embedded;

/// The Rust bridge exports used by the TSX shell.
#[native_module("dsa-native")]
fn native(registry: &mut Registry) {
    registry.module::<Contract>();
    registry.module::<embedded::EmbeddedServer>();
}

/// Runtime metadata presented by the TSX shell.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct ContractInfo {
    pub api_version: String,
    pub plugin_api: String,
    pub stage: String,
    pub providers: u32,
    pub strategies: u32,
    pub notification_channels: u32,
    pub pages: u32,
}

/// Read-only bridge over the core's compiled contract metadata.
#[module]
pub struct Contract;

#[module]
impl Contract {
    /// Version and feature counts compiled into this build.
    pub fn summary() -> ContractInfo {
        ContractInfo {
            api_version: env!("CARGO_PKG_VERSION").to_owned(),
            plugin_api: "1.0".to_owned(),
            stage: "phase-2".to_owned(),
            providers: 16,
            strategies: 20,
            notification_channels: 15,
            pages: 12,
        }
    }

    /// Stable navigation contributions consumed by the TSX shell.
    /// The keys are route ids; values are `[label, icon, section]`.
    pub fn navigation() -> BTreeMap<String, Vec<String>> {
        [
            ("home", "今日概览", "dashboard", "research"),
            ("agent", "策略问股", "bot", "research"),
            ("screener", "智能选股", "list-filter", "research"),
            ("holdings", "真实持仓", "briefcase", "portfolio"),
            ("signals", "决策信号", "activity", "portfolio"),
            ("backtest", "历史回测", "history", "portfolio"),
            ("alerts", "提醒", "bell", "portfolio"),
            ("data", "数据中心", "database", "system"),
            ("usage", "Token 用量", "gauge", "system"),
            ("settings", "系统设置", "settings", "system"),
            ("gallery", "组件画廊", "sparkles", "system"),
        ]
        .into_iter()
        .map(|(id, label, icon, section)| {
            (
                id.to_owned(),
                vec![label.to_owned(), icon.to_owned(), section.to_owned()],
            )
        })
        .collect()
    }

    /// Declared plugin ids expected from the full build.
    pub fn plugin_matrix() -> Vec<String> {
        let market = [
            "tencent", "tushare", "akshare", "efinance", "baostock", "yfinance", "pytdx",
            "longbridge", "tickflow", "tickplus", "finnhub", "alphavantage", "hithink",
            "miaoxiang", "tw_institutional", "futu",
        ];
        market
            .into_iter()
            .map(|name| format!("market.{name}"))
            .collect()
    }

    /// Stable checks for provider payloads in fixture mode.
    pub fn positive_change(value: f64, previous: f64) -> String {
        if previous == 0.0 {
            return "0.00%".into();
        }
        let percent = (value - previous) / previous * 100.0;
        format!("{percent:+.2}%")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summary_has_full_contract_counts() {
        let summary = Contract::summary();
        assert_eq!(summary.providers, 16);
        assert_eq!(summary.strategies, 20);
        assert_eq!(summary.notification_channels, 15);
    }

    #[test]
    fn navigation_is_complete_and_stable() {
        let navigation = Contract::navigation();
        assert_eq!(navigation.len(), 11);
        assert_eq!(navigation["home"], vec!["今日概览", "dashboard", "research"]);
    }

    #[test]
    fn change_formatting_uses_explicit_sign() {
        assert_eq!(Contract::positive_change(110.0, 100.0), "+10.00%");
        assert_eq!(Contract::positive_change(90.0, 100.0), "-10.00%");
    }
}

