//! Deterministic fundamental scoring for a snapshot payload.

use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct FundamentalInput {
    pub code: String,
    pub revenue: Option<f64>,
    pub revenue_yoy_pct: Option<f64>,
    pub net_profit: Option<f64>,
    pub net_profit_yoy_pct: Option<f64>,
    pub roe_pct: Option<f64>,
    pub gross_margin_pct: Option<f64>,
    pub debt_ratio_pct: Option<f64>,
    pub pe_ttm: Option<f64>,
    pub pb: Option<f64>,
    pub market_cap: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FundamentalScore {
    pub code: String,
    pub score: i64,
    pub quality: String,
    pub valuation: String,
    pub growth: String,
    pub notes: Vec<String>,
}

impl FundamentalInput {
    pub fn from_payload(code: &str, payload: &Value) -> Self {
        let number = |key: &str| payload.get(key).and_then(Value::as_f64);
        Self {
            code: code.to_owned(),
            revenue: number("revenue"),
            revenue_yoy_pct: number("revenue_yoy_pct").or_else(|| number("revenue_yoy")),
            net_profit: number("net_profit"),
            net_profit_yoy_pct: number("net_profit_yoy_pct").or_else(|| number("net_profit_yoy")),
            roe_pct: number("roe_pct").or_else(|| number("roe")),
            gross_margin_pct: number("gross_margin_pct").or_else(|| number("gross_margin")),
            debt_ratio_pct: number("debt_ratio_pct").or_else(|| number("debt_ratio")),
            pe_ttm: number("pe_ttm").or_else(|| number("pe")),
            pb: number("pb"),
            market_cap: number("market_cap"),
        }
    }
}

/// Score 0..100 from profitability, growth, leverage and valuation.
pub fn score_fundamentals(input: &FundamentalInput) -> FundamentalScore {
    let mut score: i64 = 50;
    let mut notes = Vec::new();
    if let Some(roe) = input.roe_pct {
        score += if roe >= 15.0 {
            20
        } else if roe >= 8.0 {
            10
        } else if roe < 0.0 {
            -15
        } else {
            0
        };
        notes.push(format!("ROE {roe:.1}%"));
    }
    if let Some(growth) = input.net_profit_yoy_pct {
        score += if growth >= 20.0 {
            15
        } else if growth >= 0.0 {
            5
        } else if growth <= -20.0 {
            -15
        } else {
            -5
        };
        notes.push(format!("net profit YoY {growth:.1}%"));
    }
    if let Some(growth) = input.revenue_yoy_pct {
        score += if growth >= 15.0 {
            10
        } else if growth >= 0.0 {
            3
        } else {
            -8
        };
        notes.push(format!("revenue YoY {growth:.1}%"));
    }
    if let Some(debt) = input.debt_ratio_pct {
        score += if debt <= 40.0 {
            5
        } else if debt >= 75.0 {
            -10
        } else {
            0
        };
        notes.push(format!("debt ratio {debt:.1}%"));
    }
    if let Some(pe) = input.pe_ttm {
        score += if (0.0..=15.0).contains(&pe) {
            8
        } else if pe > 60.0 {
            -8
        } else {
            0
        };
        notes.push(format!("PE(TTM) {pe:.1}"));
    }
    let score = score.clamp(0, 100);
    let quality = if score >= 75 {
        "high"
    } else if score >= 55 {
        "medium"
    } else {
        "low"
    };
    let growth = match input.net_profit_yoy_pct.or(input.revenue_yoy_pct) {
        Some(value) if value >= 20.0 => "high",
        Some(value) if value >= 0.0 => "stable",
        Some(_) => "declining",
        None => "unknown",
    };
    let valuation = match (input.pe_ttm, input.pb) {
        (Some(pe), _) if pe <= 15.0 => "cheap",
        (Some(pe), _) if pe <= 40.0 => "fair",
        (Some(_), _) => "expensive",
        (None, Some(pb)) if pb <= 1.5 => "cheap",
        (None, Some(_)) => "fair",
        _ => "unknown",
    };
    FundamentalScore {
        code: input.code.clone(),
        score,
        quality: quality.to_owned(),
        valuation: valuation.to_owned(),
        growth: growth.to_owned(),
        notes,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn strong_fundamentals_score_high() {
        let input = FundamentalInput::from_payload(
            "600519",
            &json!({
                "roe": 30.0,
                "net_profit_yoy": 25.0,
                "revenue_yoy": 18.0,
                "debt_ratio": 20.0,
                "pe": 22.0
            }),
        );
        let score = score_fundamentals(&input);
        assert!(score.score >= 85, "{score:?}");
        assert_eq!(score.quality, "high");
        assert_eq!(score.growth, "high");
        assert_eq!(score.valuation, "fair");
    }

    #[test]
    fn missing_fields_degrade_to_unknown() {
        let score = score_fundamentals(&FundamentalInput::default());
        assert_eq!(score.score, 50);
        assert_eq!(score.valuation, "unknown");
        assert_eq!(score.growth, "unknown");
    }
}
