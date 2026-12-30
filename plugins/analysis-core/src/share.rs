//! Shareable report rendering without a browser: standalone HTML and SVG.

use crate::report::{AnalysisReport, render_markdown};

fn escape_html(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn escape_xml(value: &str) -> String {
    escape_html(value).replace('\'', "&apos;")
}

fn strategy_rows(report: &AnalysisReport) -> Vec<(String, String)> {
    let Some(strategy) = &report.strategy else {
        return Vec::new();
    };
    [
        ("理想买入点", strategy.ideal_buy.clone()),
        ("次优买入点", strategy.secondary_buy.clone()),
        ("止损位", strategy.stop_loss.clone()),
        ("目标位", strategy.take_profit.clone()),
    ]
    .into_iter()
    .filter_map(|(label, value)| value.map(|value| (label.to_owned(), value)))
    .collect()
}

/// Standalone HTML page for a report (dark card, inline CSS, no scripts).
pub fn render_share_html(report: &AnalysisReport) -> String {
    let name = report.meta.stock_name.as_deref().unwrap_or(&report.meta.stock_code);
    let title = format!("{} ({}) 分析报告", name, report.meta.stock_code);
    let summary = report.summary.analysis_summary.as_deref().unwrap_or("");
    let advice = report
        .summary
        .action_label
        .as_deref()
        .or(report.summary.operation_advice.as_deref())
        .unwrap_or("暂无信号");
    let trend = report.summary.trend_prediction.as_deref().unwrap_or("N/A");
    let mut rows = String::new();
    for (label, value) in strategy_rows(report) {
        rows.push_str(&format!(
            "<tr><td>{}</td><td>{}</td></tr>",
            escape_html(&label),
            escape_html(&value)
        ));
    }
    let table = if rows.is_empty() {
        String::new()
    } else {
        format!("<table><thead><tr><th>点位</th><th>价格</th></tr></thead><tbody>{rows}</tbody></table>")
    };
    let markdown = render_markdown(report);
    format!(
        "<!doctype html><html lang=\"zh-CN\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\
         <title>{title}</title>\
         <style>\
         body{{margin:0;padding:24px;background:#0f172a;color:#e2e8f0;font-family:system-ui,-apple-system,'PingFang SC',sans-serif;}}\
         .card{{max-width:720px;margin:0 auto;background:#1e293b;border-radius:16px;padding:24px;box-shadow:0 10px 30px rgba(0,0,0,.35);}}\
         h1{{font-size:22px;margin:0 0 4px;}} .meta{{color:#94a3b8;font-size:13px;margin-bottom:16px;}}\
         .advice{{display:inline-block;padding:4px 12px;border-radius:999px;background:#0ea5e9;color:#fff;font-weight:600;}}\
         .trend{{margin-left:8px;color:#cbd5e1;}} .summary{{margin:16px 0;line-height:1.7;}}\
         table{{width:100%;border-collapse:collapse;margin:16px 0;}} th,td{{padding:8px 10px;border-bottom:1px solid #334155;text-align:left;}}\
         pre{{white-space:pre-wrap;word-break:break-word;background:#0f172a;padding:16px;border-radius:12px;font-size:13px;}}\
         </style></head><body><div class=\"card\">\
         <h1>{title}</h1><div class=\"meta\">{date} · {backend}</div>\
         <span class=\"advice\">{advice}</span><span class=\"trend\">{trend}</span>\
         <p class=\"summary\">{summary}</p>{table}\
         <pre>{markdown}</pre></div></body></html>",
        title = escape_html(&title),
        date = escape_html(report.meta.created_at.as_deref().unwrap_or("")),
        backend = escape_html(report.meta.model_used.as_deref().unwrap_or("deterministic")),
        advice = escape_html(advice),
        trend = escape_html(trend),
        summary = escape_html(summary),
        markdown = escape_html(&markdown),
    )
}

/// Deterministic SVG share card for a report.
pub fn render_share_svg(report: &AnalysisReport) -> String {
    let name = report.meta.stock_name.as_deref().unwrap_or(&report.meta.stock_code);
    let title = format!("{} ({})", name, report.meta.stock_code);
    let summary = report.summary.analysis_summary.as_deref().unwrap_or("");
    let short_summary: String = summary.chars().take(120).collect();
    let advice = report
        .summary
        .action_label
        .as_deref()
        .or(report.summary.operation_advice.as_deref())
        .unwrap_or("N/A");
    let trend = report.summary.trend_prediction.as_deref().unwrap_or("N/A");
    let score = report
        .summary
        .sentiment_score
        .map(|value| value.to_string())
        .unwrap_or_else(|| "N/A".into());
    let date = report.meta.created_at.as_deref().unwrap_or("");
    let mut lines = String::new();
    for (index, (label, value)) in strategy_rows(report).into_iter().enumerate() {
        lines.push_str(&format!(
            "<text x=\"48\" y=\"{}\" fill=\"#cbd5e1\" font-size=\"16\">{}</text>\
             <text x=\"252\" y=\"{}\" fill=\"#f8fafc\" font-size=\"16\" font-weight=\"600\">{}</text>",
            let_y(index),
            escape_xml(&label),
            let_y(index),
            escape_xml(&value),
        ));
    }
    format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"800\" height=\"520\" viewBox=\"0 0 800 520\">\
         <rect width=\"800\" height=\"520\" fill=\"#0f172a\"/>\
         <rect x=\"24\" y=\"24\" width=\"752\" height=\"472\" rx=\"20\" fill=\"#1e293b\"/>\
         <text x=\"48\" y=\"78\" fill=\"#f8fafc\" font-size=\"28\" font-weight=\"700\">{title}</text>\
         <text x=\"48\" y=\"108\" fill=\"#94a3b8\" font-size=\"14\">{date} · {backend}</text>\
         <rect x=\"48\" y=\"132\" width=\"160\" height=\"36\" rx=\"18\" fill=\"#0ea5e9\"/>\
         <text x=\"128\" y=\"156\" fill=\"#ffffff\" font-size=\"16\" font-weight=\"700\" text-anchor=\"middle\">{advice}</text>\
         <text x=\"228\" y=\"156\" fill=\"#cbd5e1\" font-size=\"16\">{trend} · 评分 {score}</text>\
         <text x=\"48\" y=\"204\" fill=\"#e2e8f0\" font-size=\"16\">{summary}</text>\
         {lines}\
         <text x=\"48\" y=\"470\" fill=\"#64748b\" font-size=\"12\">Generated by DSA analysis-core (deterministic share card)</text>\
         </svg>",
        title = escape_xml(&title),
        date = escape_xml(date),
        backend = escape_xml(report.meta.model_used.as_deref().unwrap_or("deterministic")),
        advice = escape_xml(advice),
        trend = escape_xml(trend),
        score = escape_xml(&score),
        summary = escape_xml(&short_summary),
    )
}

fn let_y(index: usize) -> usize {
    250 + index * 32
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::service::report_from_row;
    use crate::report::HistoryRow;

    fn sample() -> AnalysisReport {
        report_from_row(&HistoryRow {
            id: 1,
            query_id: Some("q1".into()),
            code: "600519".into(),
            name: Some("贵州茅台".into()),
            report_type: Some("detailed".into()),
            sentiment_score: Some(80),
            operation_advice: Some("买入".into()),
            trend_prediction: Some("看多".into()),
            analysis_summary: Some("summary <text>".into()),
            raw_result: Some("{\"operation_advice\":\"买入\",\"report_language\":\"zh\"}".into()),
            news_content: None,
            context_snapshot: None,
            ideal_buy: Some(1700.0),
            secondary_buy: None,
            stop_loss: Some(1600.0),
            take_profit: Some(1850.0),
            created_at: Some("2026-01-01T12:00:00".into()),
        })
    }

    #[test]
    fn html_is_standalone_and_escaped() {
        let html = render_share_html(&sample());
        assert!(html.starts_with("<!doctype html>"));
        assert!(html.contains("贵州茅台"));
        assert!(html.contains("summary &lt;text&gt;"));
        assert!(html.contains("<table>"));
    }

    #[test]
    fn svg_contains_report_card_text() {
        let svg = render_share_svg(&sample());
        assert!(svg.starts_with("<svg"));
        assert!(svg.contains("600519"));
        assert!(svg.contains("买入"));
        assert!(svg.contains("止损位"));
    }
}
