//! Deterministic cross-asset summary (equities, bonds, gold, dollar, oil).

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AssetSeries {
    pub symbol: String,
    pub asset_class: String,
    /// Daily closes ordered oldest to newest.
    pub closes: Vec<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AssetMetric {
    pub symbol: String,
    pub asset_class: String,
    pub return_20d: Option<f64>,
    pub volatility_20d: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CrossAssetSummary {
    pub regime: String,
    pub score: f64,
    pub assets: Vec<AssetMetric>,
}

fn return_pct(closes: &[f64], window: usize) -> Option<f64> {
    if closes.len() <= window {
        return None;
    }
    let start = closes[closes.len() - 1 - window];
    let end = closes[closes.len() - 1];
    (start > 0.0).then_some((end - start) / start * 100.0)
}

fn vol(closes: &[f64], window: usize) -> Option<f64> {
    if closes.len() <= window {
        return None;
    }
    let slice = &closes[closes.len() - window - 1..];
    let returns: Vec<f64> = slice
        .windows(2)
        .filter(|pair| pair[0] > 0.0)
        .map(|pair| (pair[1] - pair[0]) / pair[0] * 100.0)
        .collect();
    if returns.len() < 2 {
        return None;
    }
    let mean = returns.iter().sum::<f64>() / returns.len() as f64;
    let variance = returns
        .iter()
        .map(|value| (value - mean).powi(2))
        .sum::<f64>()
        / returns.len() as f64;
    Some(variance.sqrt())
}

/// Score risk appetite: equity/gold gains raise it, dollar/bond gains lower it.
pub fn summarize(series: &[AssetSeries]) -> CrossAssetSummary {
    let mut assets = Vec::new();
    let mut score = 0.0;
    for item in series {
        let r20 = return_pct(&item.closes, 20);
        let v20 = vol(&item.closes, 20);
        if let Some(value) = r20 {
            let class = item.asset_class.to_ascii_lowercase();
            let weight = match class.as_str() {
                "equity" | "stock" => 1.0,
                "gold" | "commodity" => 0.4,
                "bond" | "treasury" => -0.5,
                "usd" | "dollar" | "fx" => -0.6,
                _ => 0.2,
            };
            score += value * weight;
        }
        assets.push(AssetMetric {
            symbol: item.symbol.clone(),
            asset_class: item.asset_class.clone(),
            return_20d: r20.map(|v| (v * 100.0).round() / 100.0),
            volatility_20d: v20.map(|v| (v * 100.0).round() / 100.0),
        });
    }
    let score = (score * 100.0).round() / 100.0;
    let regime = if score > 1.0 {
        "risk_on"
    } else if score < -1.0 {
        "risk_off"
    } else {
        "mixed"
    };
    CrossAssetSummary {
        regime: regime.to_owned(),
        score,
        assets,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn trend(symbol: &str, class: &str, step: f64) -> AssetSeries {
        AssetSeries {
            symbol: symbol.into(),
            asset_class: class.into(),
            closes: (0..25).map(|i| 100.0 + i as f64 * step).collect(),
        }
    }

    #[test]
    fn rising_equities_are_risk_on() {
        let summary = summarize(&[
            trend("SPX", "equity", 1.0),
            trend("DXY", "usd", -0.3),
        ]);
        assert_eq!(summary.regime, "risk_on");
        assert!(summary.score > 1.0);
        assert_eq!(summary.assets.len(), 2);
    }

    #[test]
    fn falling_equities_and_rising_dollar_are_risk_off() {
        let summary = summarize(&[
            trend("SPX", "equity", -1.0),
            trend("DXY", "usd", 0.5),
        ]);
        assert_eq!(summary.regime, "risk_off");
    }
}
