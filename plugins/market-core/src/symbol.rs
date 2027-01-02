//! Symbol normalization shared by every provider adapter. Mirrors the upstream
//! `normalize_stock_code` rules so adapters agree on market prefixes and suffixes.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Market {
    Cn,
    Hk,
    Us,
    Jp,
    Kr,
    Tw,
    Au,
}

impl Market {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Cn => "cn",
            Self::Hk => "hk",
            Self::Us => "us",
            Self::Jp => "jp",
            Self::Kr => "kr",
            Self::Tw => "tw",
            Self::Au => "au",
        }
    }

    pub fn currency(self) -> &'static str {
        match self {
            Self::Cn => "CNY",
            Self::Hk => "HKD",
            Self::Us => "USD",
            Self::Jp => "JPY",
            Self::Kr => "KRW",
            Self::Tw => "TWD",
            Self::Au => "AUD",
        }
    }
}

/// Returns the base code with exchange prefixes/suffixes stripped:
/// `SH600519`/`600519.SH` -> `600519`; `HK00700`/`1810.HK` -> `HK01810`.
pub fn normalize(raw: &str) -> String {
    let code = raw.trim();
    let upper = code.to_ascii_uppercase();

    if let Some(rest) = upper.strip_prefix("HK") {
        if !rest.starts_with('.') && !rest.is_empty() && rest.len() <= 5 && rest.chars().all(|c| c.is_ascii_digit()) {
            return format!("HK{rest:0>5}");
        }
    }
    for prefix in ["SH.", "SZ.", "SS."] {
        if let Some(rest) = upper.strip_prefix(prefix) {
            if (5..=6).contains(&rest.len()) && rest.chars().all(|c| c.is_ascii_digit()) {
                return rest.to_owned();
            }
        }
    }
    if let Some(rest) = upper.strip_prefix("BJ.") {
        if rest.len() == 6 && rest.chars().all(|c| c.is_ascii_digit()) {
            return rest.to_owned();
        }
    }
    for prefix in ["SH", "SZ", "SS"] {
        if let Some(rest) = upper.strip_prefix(prefix) {
            if (5..=6).contains(&rest.len()) && rest.chars().all(|c| c.is_ascii_digit()) {
                return rest.to_owned();
            }
        }
    }
    if let Some(rest) = upper.strip_prefix("BJ") {
        if rest.len() == 6 && rest.chars().all(|c| c.is_ascii_digit()) {
            return rest.to_owned();
        }
    }
    if let Some((base, suffix)) = code.rsplit_once('.') {
        let suffix_upper = suffix.to_ascii_uppercase();
        let base_upper = base.to_ascii_uppercase();
        match suffix_upper.as_str() {
            "SH" | "SZ" | "SS" | "BJ" if base.chars().all(|c| c.is_ascii_digit()) => {
                return base.to_owned();
            }
            "HK" if base.chars().all(|c| c.is_ascii_digit()) && base.len() <= 5 => {
                return format!("HK{base:0>5}");
            }
            "KS" | "KQ" if base.len() == 6 => return format!("{base}.{suffix_upper}"),
            "T" if (4..=5).contains(&base.len()) => return format!("{base}.{suffix_upper}"),
            "TW" | "TWO" if (4..=6).contains(&base.len()) => {
                return format!("{base}.{suffix_upper}");
            }
            "AX" => return format!("{base_upper}.AX"),
            _ => {}
        }
        if base_upper == "SH" || base_upper == "SS" || base_upper == "SZ" || base_upper == "BJ" {
            if suffix.chars().all(|c| c.is_ascii_digit()) {
                return suffix.to_owned();
            }
        }
    }
    code.to_owned()
}

/// Lowercase exchange prefix used by Tencent/Sina/other CN quote endpoints.
/// `600519` -> `sh600519`, `000001` -> `sz000001`, `920748` -> `bj920748`, `00700` -> `hk00700`.
pub fn cn_prefixed(raw: &str) -> String {
    let normalized = normalize(raw);
    if normalized.starts_with("HK") {
        return normalized.to_ascii_lowercase();
    }
    if normalized.len() == 6 && normalized.chars().all(|c| c.is_ascii_digit()) {
        let prefix = match normalized.as_bytes()[0] {
            b'6' => "sh",
            b'9' => "bj",
            b'5' => "sh",
            b'1' if normalized.starts_with("15") || normalized.starts_with("16") || normalized.starts_with("18") => "sz",
            _ => "sz",
        };
        return format!("{prefix}{normalized}");
    }
    normalized.to_ascii_lowercase()
}

/// Detects the market from a normalized or explicit symbol.
pub fn market_of(raw: &str) -> Market {
    let normalized = normalize(raw);
    let upper = normalized.to_ascii_uppercase();
    if upper.starts_with("HK") {
        return Market::Hk;
    }
    if upper.ends_with(".TW") || upper.ends_with(".TWO") {
        return Market::Tw;
    }
    if upper.ends_with(".T") {
        return Market::Jp;
    }
    if upper.ends_with(".KS") || upper.ends_with(".KQ") {
        return Market::Kr;
    }
    if upper.ends_with(".AX") {
        return Market::Au;
    }
    if normalized.len() == 6 && normalized.chars().all(|c| c.is_ascii_digit()) {
        return Market::Cn;
    }
    if (4..=5).contains(&normalized.len()) && normalized.chars().all(|c| c.is_ascii_digit()) {
        return Market::Hk;
    }
    Market::Us
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_a_share_exchange_affixes() {
        assert_eq!(normalize("SH600519"), "600519");
        assert_eq!(normalize("600519.SH"), "600519");
        assert_eq!(normalize("sz.000001"), "000001");
        assert_eq!(normalize("920748.BJ"), "920748");
    }

    #[test]
    fn canonicalizes_hk_and_keeps_foreign_suffixes() {
        assert_eq!(normalize("1810.HK"), "HK01810");
        assert_eq!(normalize("hk700"), "HK00700");
        assert_eq!(normalize("7203.T"), "7203.T");
        assert_eq!(normalize("2330.TW"), "2330.TW");
        assert_eq!(normalize("AAPL"), "AAPL");
    }

    #[test]
    fn prefixed_symbols_and_markets() {
        assert_eq!(cn_prefixed("600519"), "sh600519");
        assert_eq!(cn_prefixed("000001"), "sz000001");
        assert_eq!(cn_prefixed("510300"), "sh510300");
        assert_eq!(market_of("600519"), Market::Cn);
        assert_eq!(market_of("00700"), Market::Hk);
        assert_eq!(market_of("NVDA"), Market::Us);
        assert_eq!(market_of("7203.T"), Market::Jp);
    }
}
