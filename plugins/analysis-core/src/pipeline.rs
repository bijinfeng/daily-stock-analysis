//! Deterministic analysis pipeline: turns cached SQLite data into persisted
//! `analysis_history` rows without any external provider.

use crate::error::{AnalysisError, Result};
use chrono::Utc;
use rusqlite::{Connection, params};
use serde_json::{Value, json};

#[derive(Debug, Clone)]
pub struct AnalysisArtifact {
    pub query_id: String,
    pub code: String,
    pub name: Option<String>,
    pub report_type: String,
    pub sentiment_score: Option<i64>,
    pub operation_advice: Option<String>,
    pub trend_prediction: Option<String>,
    pub analysis_summary: Option<String>,
    pub raw_result: Value,
    pub news_content: Option<String>,
    pub context_snapshot: Value,
    pub ideal_buy: Option<f64>,
    pub secondary_buy: Option<f64>,
    pub stop_loss: Option<f64>,
    pub take_profit: Option<f64>,
    pub created_at: String,
}

#[derive(Debug, Clone, Default)]
struct DailyBar {
    date: String,
    close: f64,
    volume: Option<f64>,
    amount: Option<f64>,
    pct_chg: Option<f64>,
    ma5: Option<f64>,
    ma10: Option<f64>,
    ma20: Option<f64>,
    volume_ratio: Option<f64>,
}

fn db(error: rusqlite::Error) -> AnalysisError {
    AnalysisError::Database(error.to_string())
}

fn load_bars(conn: &Connection, code: &str, limit: usize) -> Result<Vec<DailyBar>> {
    let mut stmt = conn
        .prepare(
            "SELECT date, close, volume, amount, pct_chg, ma5, ma10, ma20, volume_ratio \
             FROM stock_daily WHERE code = ?1 AND close IS NOT NULL \
             ORDER BY date DESC LIMIT ?2",
        )
        .map_err(db)?;
    let mut bars: Vec<DailyBar> = stmt
        .query_map(params![code, limit as i64], |row| {
            Ok(DailyBar {
                date: row.get(0)?,
                close: row.get(1)?,
                volume: row.get(2)?,
                amount: row.get(3)?,
                pct_chg: row.get(4)?,
                ma5: row.get(5)?,
                ma10: row.get(6)?,
                ma20: row.get(7)?,
                volume_ratio: row.get(8)?,
            })
        })
        .map_err(db)?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(db)?;
    bars.reverse();
    Ok(bars)
}

fn mean_last(bars: &[DailyBar], window: usize) -> Option<f64> {
    if bars.len() < window || window == 0 {
        return None;
    }
    let sum: f64 = bars[bars.len() - window..]
        .iter()
        .map(|bar| bar.close)
        .sum();
    Some(sum / window as f64)
}

fn round2(value: f64) -> f64 {
    (value * 100.0).round() / 100.0
}

fn advice_for(score: i64, language: &str) -> (&'static str, &'static str) {
    match (score, language) {
        (s, "en") if s >= 70 => ("Buy", "Bullish"),
        (s, "en") if s >= 55 => ("Hold", "Mildly bullish"),
        (s, "en") if s >= 40 => ("Watch", "Range-bound"),
        (_, "en") => ("Sell", "Bearish"),
        (s, _) if s >= 70 => ("买入", "看多"),
        (s, _) if s >= 55 => ("持有", "偏多震荡"),
        (s, _) if s >= 40 => ("观望", "震荡整理"),
        _ => ("卖出", "偏空"),
    }
}

/// Deterministic single-stock analysis from cached `stock_daily` bars.
pub fn analyze_stock(
    conn: &Connection,
    code: &str,
    report_type: &str,
    language: &str,
    model_used: Option<&str>,
) -> Result<AnalysisArtifact> {
    let code = code.trim();
    if code.is_empty() {
        return Err(AnalysisError::Validation("stock code is required".into()));
    }
    let language = if language.eq_ignore_ascii_case("en") {
        "en"
    } else {
        "zh"
    };
    let report_type = if report_type.trim().is_empty() {
        "detailed"
    } else {
        report_type.trim()
    };
    let bars = load_bars(conn, code, 60)?;
    let latest = bars.last();
    let close = latest.map(|bar| bar.close).unwrap_or(0.0);
    let ma5 = latest
        .and_then(|bar| bar.ma5)
        .or_else(|| mean_last(&bars, 5));
    let ma10 = latest
        .and_then(|bar| bar.ma10)
        .or_else(|| mean_last(&bars, 10));
    let ma20 = latest
        .and_then(|bar| bar.ma20)
        .or_else(|| mean_last(&bars, 20));
    let pct_chg = latest.and_then(|bar| bar.pct_chg).or_else(|| {
        let n = bars.len();
        (n >= 2 && bars[n - 2].close > 0.0)
            .then(|| (bars[n - 1].close - bars[n - 2].close) / bars[n - 2].close * 100.0)
    });
    let volume_ratio = latest.and_then(|bar| bar.volume_ratio).or_else(|| {
        let n = bars.len();
        if n < 2 {
            return None;
        }
        let prev_avg: f64 = bars[n.saturating_sub(6)..n - 1]
            .iter()
            .filter_map(|bar| bar.volume)
            .sum::<f64>()
            / (n - 1 - n.saturating_sub(6)).max(1) as f64;
        let last_volume = bars[n - 1].volume?;
        (prev_avg > 0.0).then_some(last_volume / prev_avg)
    });

    let has_data = latest.is_some();
    let mut score: i64 = 50;
    if has_data {
        if let Some(ma5) = ma5 {
            if close > ma5 {
                score += 15;
            } else {
                score -= 10;
            }
        }
        if let (Some(ma5), Some(ma10)) = (ma5, ma10) {
            score += if ma5 > ma10 { 10 } else { -10 };
        }
        if let (Some(ma10), Some(ma20)) = (ma10, ma20) {
            score += if ma10 > ma20 { 10 } else { -10 };
        }
        if let Some(ma20) = ma20 {
            score += if close > ma20 { 10 } else { -10 };
        }
        if let Some(change) = pct_chg {
            score += if change > 0.0 { 5 } else if change < 0.0 { -5 } else { 0 };
        }
        if let Some(ratio) = volume_ratio {
            if ratio > 1.5 && pct_chg.unwrap_or(0.0) > 0.0 {
                score += 5;
            }
        }
        if bars.len() >= 6 {
            let base = bars[bars.len() - 6].close;
            if base > 0.0 && (close - base) / base > 0.03 {
                score += 5;
            }
        }
    }
    let score = score.clamp(0, 100);
    let (advice, trend) = advice_for(score, language);

    let (ideal_buy, secondary_buy, stop_loss, take_profit) = if has_data && close > 0.0 {
        let ideal = ma5.filter(|value| *value > 0.0 && *value <= close).unwrap_or(close * 0.98);
        let secondary = ma10.filter(|value| *value > 0.0 && *value <= ideal).unwrap_or(ideal * 0.97);
        let stop = ma20
            .filter(|value| *value > 0.0 && *value < close)
            .map(|value| value * 0.97)
            .unwrap_or(close * 0.92);
        let target = close * 1.08;
        (
            Some(round2(ideal)),
            Some(round2(secondary)),
            Some(round2(stop)),
            Some(round2(target)),
        )
    } else {
        (None, None, None, None)
    };

    let summary = if !has_data {
        if language == "en" {
            format!(
                "No cached daily bars for {code}; deterministic report generated without price data."
            )
        } else {
            format!("本地数据库暂无 {code} 的日线缓存，已生成无行情数据的确定性报告。")
        }
    } else if language == "en" {
        format!(
            "Deterministic review: close {close:.2}, change {:.2}%, MA5/10/20 {}, {}, {}, score {score}. Trend: {trend}.",
            pct_chg.unwrap_or(0.0),
            ma5.map(|v| format!("{v:.2}")).unwrap_or_else(|| "N/A".into()),
            ma10.map(|v| format!("{v:.2}")).unwrap_or_else(|| "N/A".into()),
            ma20.map(|v| format!("{v:.2}")).unwrap_or_else(|| "N/A".into()),
        )
    } else {
        format!(
            "确定性分析：最新收盘 {close:.2}，涨跌幅 {:.2}%，MA5/10/20 为 {} / {} / {}，综合评分 {score}，趋势判断：{trend}。",
            pct_chg.unwrap_or(0.0),
            ma5.map(|v| format!("{v:.2}")).unwrap_or_else(|| "N/A".into()),
            ma10.map(|v| format!("{v:.2}")).unwrap_or_else(|| "N/A".into()),
            ma20.map(|v| format!("{v:.2}")).unwrap_or_else(|| "N/A".into()),
        )
    };

    let model = model_used.unwrap_or("deterministic");
    let raw_result = json!({
        "operation_advice": advice,
        "sentiment_score": score,
        "trend_prediction": trend,
        "report_language": language,
        "model_used": model,
        "data_points": bars.len(),
        "indicators": {
            "close": (has_data).then_some(close),
            "change_pct": pct_chg,
            "ma5": ma5,
            "ma10": ma10,
            "ma20": ma20,
            "volume_ratio": volume_ratio,
            "last_date": latest.map(|bar| bar.date.clone()),
            "amount": latest.and_then(|bar| bar.amount),
        },
        "dashboard": {
            "core_conclusion": {
                "time_sensitivity": if language == "en" { "short-term" } else { "短线" },
                "one_sentence": summary,
            },
            "battle_plan": {
                "position_strategy": {
                    "suggested_position": if score >= 70 { "30%-50%" } else if score >= 55 { "10%-30%" } else { "0%-10%" },
                    "entry_plan": ideal_buy.map(|v| format!("回踩 {v:.2} 附近分批介入")),
                    "risk_control": stop_loss.map(|v| format!("跌破 {v:.2} 止损")),
                }
            }
        }
    });
    let context_snapshot = json!({
        "enhanced_context": {
            "realtime": {
                "price": (has_data).then_some(close),
                "change_pct": pct_chg,
                "volume_ratio": volume_ratio,
            }
        }
    });
    Ok(AnalysisArtifact {
        query_id: format!(
            "analysis-{code}-{}",
            Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ),
        code: code.to_owned(),
        name: None,
        report_type: report_type.to_owned(),
        sentiment_score: Some(score),
        operation_advice: Some(advice.to_owned()),
        trend_prediction: Some(trend.to_owned()),
        analysis_summary: Some(summary),
        raw_result,
        news_content: None,
        context_snapshot,
        ideal_buy,
        secondary_buy,
        stop_loss,
        take_profit,
        created_at: Utc::now().format("%Y-%m-%dT%H:%M:%S").to_string(),
    })
}

/// Deterministic market review from the latest market-sentiment snapshot or,
/// when none exists, from cached `stock_daily` breadth on the latest date.
pub fn market_review(
    conn: &Connection,
    region: &str,
    trade_date: Option<&str>,
    language: &str,
    model_used: Option<&str>,
) -> Result<AnalysisArtifact> {
    let region = region.trim();
    let region = if region.is_empty() { "cn" } else { region };
    let language = if language.eq_ignore_ascii_case("en") {
        "en"
    } else {
        "zh"
    };
    let end_date = trade_date
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| Utc::now().format("%Y-%m-%d").to_string());
    let snapshots = crate::sentiment::list_snapshots(conn, &end_date, 1)?;
    let snapshot = snapshots.first();

    let mut limit_up = 0i64;
    let mut limit_down = 0i64;
    let mut advancing = 0i64;
    let mut declining = 0i64;
    let mut advancing_ratio: Option<f64> = None;
    let mut source = "deterministic_breadth";
    let mut narrative_analysis: Option<String> = None;
    let mut narrative_watch: Option<String> = None;
    let mut narrative_risk: Option<String> = None;
    let mut snapshot_date: Option<String> = None;

    if let Some(snapshot) = snapshot {
        source = "market_sentiment_snapshot";
        snapshot_date = Some(snapshot.trade_date.clone());
        let metrics = &snapshot.metrics;
        limit_up = metrics.get("limit_up_count").and_then(Value::as_i64).unwrap_or(0);
        limit_down = metrics.get("limit_down_count").and_then(Value::as_i64).unwrap_or(0);
        advancing = metrics.get("advancing_count").and_then(Value::as_i64).unwrap_or(0);
        declining = metrics.get("declining_count").and_then(Value::as_i64).unwrap_or(0);
        advancing_ratio = metrics.get("advancing_ratio").and_then(Value::as_f64);
        if let Some(narrative) = &snapshot.narrative {
            narrative_analysis = narrative.analysis.clone();
            narrative_watch = narrative.next_day_watch.clone();
            narrative_risk = narrative.risk_notes.clone();
        }
    } else {
        let latest_date: Option<String> = conn
            .query_row(
                "SELECT MAX(date) FROM stock_daily WHERE date <= ?1",
                [&end_date],
                |row| row.get(0),
            )
            .map_err(db)?;
        if let Some(date) = latest_date {
            snapshot_date = Some(date.clone());
            let (adv, dec, avg_change, total_amount): (i64, i64, Option<f64>, Option<f64>) = conn
                .query_row(
                    "SELECT COALESCE(SUM(CASE WHEN pct_chg > 0 THEN 1 ELSE 0 END), 0), \
                     COALESCE(SUM(CASE WHEN pct_chg < 0 THEN 1 ELSE 0 END), 0), \
                     AVG(pct_chg), SUM(amount) FROM stock_daily WHERE date = ?1",
                    [&date],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
                )
                .map_err(db)?;
            advancing = adv;
            declining = dec;
            let total = adv + dec;
            advancing_ratio = (total > 0).then_some(adv as f64 / total as f64);
            let score_bias = avg_change.unwrap_or(0.0);
            limit_up = if score_bias > 0.0 { adv.min(50) } else { 0 };
            limit_down = if score_bias < 0.0 { dec.min(50) } else { 0 };
            let _ = total_amount;
        }
    }

    let ratio = advancing_ratio.unwrap_or_else(|| {
        let total = advancing + declining;
        if total > 0 {
            advancing as f64 / total as f64
        } else {
            0.5
        }
    });
    let score = (ratio * 100.0).round().clamp(0.0, 100.0) as i64;
    let (label, tone) = if score >= 65 {
        ("偏暖", "risk_on")
    } else if score >= 45 {
        ("分化", "neutral")
    } else {
        ("偏冷", "risk_off")
    };
    let summary = match &narrative_analysis {
        Some(text) => text.clone(),
        None => {
            if language == "en" {
                format!(
                    "Market review ({region}, {source}): advancing {advancing}, declining {declining}, breadth ratio {:.0}%, sentiment {label}.",
                    ratio * 100.0
                )
            } else {
                format!(
                    "市场复盘（{region}，数据源 {source}）：上涨 {advancing} 家、下跌 {declining} 家，涨跌比 {:.0}%，情绪{label}。",
                    ratio * 100.0
                )
            }
        }
    };
    let raw_result = json!({
        "operation_advice": "市场复盘",
        "sentiment_score": score,
        "trend_prediction": tone,
        "report_language": language,
        "model_used": model_used.unwrap_or("deterministic"),
        "source": source,
        "snapshot_date": snapshot_date,
        "breadth": {
            "advancing": advancing,
            "declining": declining,
            "advancing_ratio": ratio,
            "limit_up_count": limit_up,
            "limit_down_count": limit_down,
        },
        "narrative": {
            "analysis": narrative_analysis.clone(),
            "next_day_watch": narrative_watch.clone(),
            "risk_notes": narrative_risk.clone(),
        },
        "dashboard": {
            "core_conclusion": {
                "time_sensitivity": "next-session",
                "one_sentence": summary,
            }
        }
    });
    let context_snapshot = json!({
        "market_review_region": region,
        "market_phase_summary": {
            "tone": tone,
            "label": label,
            "score": score,
        }
    });
    let name = match region {
        "us" => Some(if language == "en" { "US Market Review" } else { "美股市场复盘" }.to_owned()),
        "hk" => Some(if language == "en" { "HK Market Review" } else { "港股市场复盘" }.to_owned()),
        _ => Some(if language == "en" { "A-Share Market Review" } else { "A股市场复盘" }.to_owned()),
    };
    Ok(AnalysisArtifact {
        query_id: format!(
            "market-review-{region}-{}",
            Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ),
        code: "MARKET".to_owned(),
        name,
        report_type: "market_review".to_owned(),
        sentiment_score: Some(score),
        operation_advice: Some("市场复盘".to_owned()),
        trend_prediction: Some(tone.to_owned()),
        analysis_summary: Some(summary),
        raw_result,
        news_content: None,
        context_snapshot,
        ideal_buy: None,
        secondary_buy: None,
        stop_loss: None,
        take_profit: None,
        created_at: Utc::now().format("%Y-%m-%dT%H:%M:%S").to_string(),
    })
}

/// Replace the summary with an LLM narrative while keeping deterministic
/// strategy levels and score intact.
pub fn apply_narrative(artifact: &mut AnalysisArtifact, narrative: &str, model: Option<&str>) {
    let text = narrative.trim();
    if text.is_empty() {
        return;
    }
    artifact.analysis_summary = Some(text.to_owned());
    if let Some(object) = artifact.raw_result.as_object_mut() {
        object.insert("llm_narrative".into(), Value::String(text.to_owned()));
        if let Some(model) = model {
            object.insert("model_used".into(), Value::String(model.to_owned()));
        }
    }
}

/// Persist an artifact into `analysis_history` and return the new row id.
pub fn save_artifact(conn: &Connection, artifact: &AnalysisArtifact) -> Result<i64> {
    conn.execute(
        "INSERT INTO analysis_history \
         (query_id, code, name, report_type, sentiment_score, operation_advice, trend_prediction, \
          analysis_summary, raw_result, news_content, context_snapshot, ideal_buy, secondary_buy, \
          stop_loss, take_profit, created_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
        params![
            artifact.query_id,
            artifact.code,
            artifact.name,
            artifact.report_type,
            artifact.sentiment_score,
            artifact.operation_advice,
            artifact.trend_prediction,
            artifact.analysis_summary,
            artifact.raw_result.to_string(),
            artifact.news_content,
            artifact.context_snapshot.to_string(),
            artifact.ideal_buy,
            artifact.secondary_buy,
            artifact.stop_loss,
            artifact.take_profit,
            artifact.created_at,
        ],
    )
    .map_err(db)?;
    Ok(conn.last_insert_rowid())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::service::report_from_row;

    fn seeded_conn() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE stock_daily (id INTEGER, code TEXT NOT NULL, \
             date TEXT NOT NULL, open REAL, high REAL, low REAL, close REAL, volume REAL, \
             amount REAL, pct_chg REAL, ma5 REAL, ma10 REAL, ma20 REAL, volume_ratio REAL, \
             data_source TEXT, volume_provenance TEXT, ohlc_provenance TEXT, canonical_id TEXT, \
             PRIMARY KEY(code, date)); \
             CREATE TABLE analysis_history (id INTEGER PRIMARY KEY AUTOINCREMENT, query_id TEXT, \
             code TEXT NOT NULL, name TEXT, report_type TEXT, sentiment_score INTEGER, \
             operation_advice TEXT, trend_prediction TEXT, analysis_summary TEXT, raw_result TEXT, \
             news_content TEXT, context_snapshot TEXT, ideal_buy REAL, secondary_buy REAL, \
             stop_loss REAL, take_profit REAL, created_at TEXT); \
             CREATE TABLE market_sentiment_snapshots (market TEXT, trade_date TEXT, payload TEXT, created_at TEXT); \
             CREATE TABLE market_sentiment_narratives (market TEXT, trade_date TEXT, payload TEXT, created_at TEXT);",
        )
        .unwrap();
        for (index, close) in [10.0, 10.2, 10.5, 10.8, 11.0, 11.4, 11.8, 12.2, 12.6, 13.0]
            .iter()
            .enumerate()
        {
            conn.execute(
                "INSERT INTO stock_daily(code, date, close, volume, pct_chg, volume_ratio) \
                 VALUES ('600519', ?1, ?2, 1000, 2.0, 1.6)",
                params![format!("2026-01-{:02}", index + 1), close],
            )
            .unwrap();
        }
        conn
    }

    #[test]
    fn deterministic_analysis_persists_and_projects() {
        let conn = seeded_conn();
        let artifact = analyze_stock(&conn, "600519", "detailed", "zh", None).unwrap();
        assert_eq!(artifact.operation_advice.as_deref(), Some("买入"));
        assert!(artifact.sentiment_score.unwrap() >= 70);
        assert!(artifact.ideal_buy.is_some());
        let id = save_artifact(&conn, &artifact).unwrap();
        let row = crate::history::find_history(&conn, &id.to_string())
            .unwrap()
            .unwrap();
        let report = report_from_row(&row);
        assert_eq!(report.meta.stock_code, "600519");
        assert_eq!(report.summary.operation_advice.as_deref(), Some("买入"));
        assert_eq!(report.summary.action.as_deref(), Some("buy"));
        assert!(report.strategy.is_some());
        assert!(report.details.is_some());
    }

    #[test]
    fn analysis_without_data_still_builds_report() {
        let conn = seeded_conn();
        let artifact = analyze_stock(&conn, "000001", "detailed", "en", None).unwrap();
        assert_eq!(artifact.sentiment_score, Some(50));
        assert!(artifact.analysis_summary.unwrap().contains("No cached daily bars"));
    }

    #[test]
    fn market_review_falls_back_to_daily_breadth() {
        let conn = seeded_conn();
        let artifact = market_review(&conn, "cn", Some("2026-12-31"), "zh", None).unwrap();
        assert_eq!(artifact.code, "MARKET");
        assert_eq!(artifact.report_type, "market_review");
        assert!(artifact.sentiment_score.unwrap() >= 90);
        let id = save_artifact(&conn, &artifact).unwrap();
        let row = crate::history::find_history(&conn, &id.to_string())
            .unwrap()
            .unwrap();
        assert_eq!(row.report_type.as_deref(), Some("market_review"));
    }

    #[test]
    fn narrative_overrides_summary_only() {
        let conn = seeded_conn();
        let mut artifact = analyze_stock(&conn, "600519", "detailed", "zh", None).unwrap();
        let before = artifact.sentiment_score;
        apply_narrative(&mut artifact, "LLM narrative", Some("demo-model"));
        assert_eq!(artifact.analysis_summary.as_deref(), Some("LLM narrative"));
        assert_eq!(artifact.sentiment_score, before);
        assert_eq!(artifact.raw_result["model_used"], "demo-model");
    }
}
