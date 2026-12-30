//! Deterministic ETF rotation ranking from cached daily close series.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RotationSeries {
    pub code: String,
    pub name: Option<String>,
    /// Daily closes ordered oldest to newest.
    pub closes: Vec<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RotationPick {
    pub rank: usize,
    pub code: String,
    pub name: Option<String>,
    pub momentum_20d: Option<f64>,
    pub momentum_60d: Option<f64>,
    pub volatility_20d: Option<f64>,
    pub score: f64,
    pub action: String,
}

fn pct_return(closes: &[f64], window: usize) -> Option<f64> {
    if closes.len() <= window {
        return None;
    }
    let start = closes[closes.len() - 1 - window];
    let end = closes[closes.len() - 1];
    (start > 0.0).then_some((end - start) / start * 100.0)
}

fn volatility(closes: &[f64], window: usize) -> Option<f64> {
    if closes.len() <= window || window < 2 {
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

/// Rank ETFs by blended 20d/60d momentum minus volatility penalty.
pub fn rank_rotation(series: &[RotationSeries], top_n: usize) -> Vec<RotationPick> {
    let mut scored: Vec<RotationPick> = series
        .iter()
        .filter_map(|item| {
            let m20 = pct_return(&item.closes, 20);
            let m60 = pct_return(&item.closes, 60);
            if m20.is_none() && m60.is_none() {
                return None;
            }
            let vol = volatility(&item.closes, 20);
            let score = m20.unwrap_or(0.0) * 0.6 + m60.unwrap_or(0.0) * 0.4
                - vol.unwrap_or(0.0) * 0.5;
            Some(RotationPick {
                rank: 0,
                code: item.code.clone(),
                name: item.name.clone(),
                momentum_20d: m20.map(|v| (v * 100.0).round() / 100.0),
                momentum_60d: m60.map(|v| (v * 100.0).round() / 100.0),
                volatility_20d: vol.map(|v| (v * 100.0).round() / 100.0),
                score: (score * 100.0).round() / 100.0,
                action: String::new(),
            })
        })
        .collect();
    scored.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.code.cmp(&b.code))
    });
    let limit = if top_n == 0 { scored.len() } else { top_n.min(scored.len()) };
    scored.truncate(limit);
    for (index, pick) in scored.iter_mut().enumerate() {
        pick.rank = index + 1;
        pick.action = if index < 2 { "hold" } else { "watch" }.to_owned();
    }
    scored
}

#[cfg(test)]
mod tests {
    use super::*;

    fn series(code: &str, step: f64) -> RotationSeries {
        RotationSeries {
            code: code.into(),
            name: None,
            closes: (0..70).map(|i| 100.0 + i as f64 * step).collect(),
        }
    }

    #[test]
    fn ranks_stronger_trend_first_and_limits() {
        let picks = rank_rotation(&[series("510300", 0.5), series("510500", 1.0)], 1);
        assert_eq!(picks.len(), 1);
        assert_eq!(picks[0].code, "510500");
        assert_eq!(picks[0].rank, 1);
        assert_eq!(picks[0].action, "hold");
        assert!(picks[0].momentum_20d.unwrap() > 0.0);
    }

    #[test]
    fn ignores_series_too_short_to_score() {
        let short = RotationSeries {
            code: "159915".into(),
            name: None,
            closes: vec![1.0, 2.0],
        };
        assert!(rank_rotation(&[short], 5).is_empty());
    }
}
