//! Deterministic report export (Markdown / JSON) for download endpoints.

use crate::report::{AnalysisReport, render_markdown};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportFormat {
    Markdown,
    Json,
}

impl ExportFormat {
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "md" | "markdown" => Some(Self::Markdown),
            "json" => Some(Self::Json),
            _ => None,
        }
    }

    pub fn content_type(self) -> &'static str {
        match self {
            Self::Markdown => "text/markdown; charset=utf-8",
            Self::Json => "application/json; charset=utf-8",
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            Self::Markdown => "md",
            Self::Json => "json",
        }
    }
}

pub fn export_filename(report: &AnalysisReport, format: ExportFormat) -> String {
    let date = report
        .meta
        .created_at
        .as_deref()
        .and_then(|value| value.get(..10))
        .unwrap_or("report");
    format!(
        "analysis-{}-{date}.{}",
        report.meta.stock_code, format.extension()
    )
}

pub fn export_report(report: &AnalysisReport, format: ExportFormat) -> String {
    match format {
        ExportFormat::Markdown => render_markdown(report),
        ExportFormat::Json => serde_json::to_string_pretty(report).unwrap_or_else(|_| "{}".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::report::HistoryRow;
    use crate::service::report_from_row;

    fn report() -> AnalysisReport {
        report_from_row(&HistoryRow {
            id: 7,
            query_id: Some("q7".into()),
            code: "000001".into(),
            name: Some("平安银行".into()),
            report_type: Some("detailed".into()),
            sentiment_score: Some(60),
            operation_advice: Some("持有".into()),
            trend_prediction: Some("震荡".into()),
            analysis_summary: Some("summary".into()),
            raw_result: Some("{}".into()),
            news_content: None,
            context_snapshot: None,
            ideal_buy: None,
            secondary_buy: None,
            stop_loss: None,
            take_profit: None,
            created_at: Some("2026-02-03T09:00:00".into()),
        })
    }

    #[test]
    fn exports_markdown_and_json_with_filenames() {
        let report = report();
        let markdown = export_report(&report, ExportFormat::Markdown);
        assert!(markdown.starts_with("# 📊"));
        let json = export_report(&report, ExportFormat::Json);
        let parsed: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed["meta"]["stock_code"], "000001");
        assert_eq!(
            export_filename(&report, ExportFormat::Markdown),
            "analysis-000001-2026-02-03.md"
        );
        assert_eq!(
            export_filename(&report, ExportFormat::Json),
            "analysis-000001-2026-02-03.json"
        );
        assert!(ExportFormat::parse("MD").is_some());
        assert!(ExportFormat::parse("xml").is_none());
    }
}
