//! Request-scoped daily-feature enrichment port and fail-closed shortlist stage.
//!
//! Providers calculate features from daily history; they cannot change snapshot
//! identity, liquidity or other non-daily observations. No network client or
//! global provider is selected here. The host must enforce an async deadline.

use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;

use serde_json::Value;

use crate::filter::matching_indices;
use crate::models::{
    DAILY_FEATURE_FIELDS, filters_for_market, requires_daily_features, without_daily_filters,
};
use crate::normalize::normalize_code;
use crate::post_analysis::normalize_post_analyzers;
use crate::strategy::required_daily_fields;
use crate::{Result, ScreenRequest, ScreeningError, ScreeningService};

pub const DEFAULT_DAILY_CANDIDATE_LIMIT: usize = 100;
/// Hard ceiling even when a host accidentally configures an unbounded pool.
pub const MAX_DAILY_CANDIDATES: usize = 200;

pub type DailyFeatureFuture<'a> =
    Pin<Box<dyn Future<Output = std::result::Result<BTreeMap<String, Value>, String>> + Send + 'a>>;

/// Batch features keyed by the requested canonical code. Missing/partial records
/// are permitted but never imply eligibility. A batch error aborts the run.
pub trait DailyFeatureProvider: Send + Sync {
    fn enrich<'a>(&'a self, market: &'a str, codes: &'a [String]) -> DailyFeatureFuture<'a>;
}

fn has_features(row: &Value, required: &[String]) -> bool {
    required.iter().all(|field| {
        row.get(field).is_some_and(|value| {
            !value.is_null() && !value.as_str().is_some_and(|text| text.trim().is_empty())
        })
    })
}

impl ScreeningService {
    /// Coarse snapshot gate → bounded enrichment → full hard gate → scoring.
    /// The bounded pool follows snapshot order (no scores computed on ineligible
    /// rows). `max_output` is applied only by the final, full-filtered pipeline.
    pub async fn screen_with_daily(
        &self,
        request: &ScreenRequest,
        provider: Option<&dyn DailyFeatureProvider>,
        candidate_limit: usize,
    ) -> Result<crate::models::ScreenResult> {
        let (strategy, market) = self.resolve_strategy(request)?;
        // Invalid requests must not invoke a provider or mask the caller's
        // validation error behind an unavailable/slow enrichment adapter.
        normalize_post_analyzers(&request.post_analyzers).map_err(ScreeningError::Validation)?;
        let filters = filters_for_market(&strategy.screening.hard_filters, &market);
        if !requires_daily_features(&filters) {
            return self.screen_resolved(request, &strategy, market);
        }
        if candidate_limit == 0 {
            return Err(ScreeningError::Validation(
                "daily candidate limit must be positive".into(),
            ));
        }
        let coarse = matching_indices(&request.rows, &without_daily_filters(&filters));
        let limit = candidate_limit.min(MAX_DAILY_CANDIDATES);
        let required = required_daily_fields(&filters);
        let mut rows = Vec::new();
        let mut pending = Vec::new();
        let mut codes = Vec::new();
        let mut omitted = 0;
        for index in coarse {
            let row = &request.rows[index];
            if !has_features(row, &required) {
                let code = normalize_code(row.get("code"), true);
                if !code.is_empty() {
                    if pending.len() >= limit {
                        omitted += 1;
                        continue;
                    }
                    if !codes.contains(&code) {
                        codes.push(code.clone());
                    }
                    pending.push((rows.len(), code));
                }
            }
            // Complete supplied observations require no provider budget, but
            // must still reach the same full hard-filter gate, even past the cap.
            rows.push(row.clone());
        }
        let attempted = !codes.is_empty();
        let mut success_count = 0;
        if attempted {
            let provider = provider.ok_or_else(|| {
                ScreeningError::DailyEnrichment(
                    "required daily features are missing and no daily provider is attached".into(),
                )
            })?;
            let features = provider
                .enrich(&market, &codes)
                .await
                .map_err(ScreeningError::DailyEnrichment)?;
            for (index, code) in &pending {
                let row = rows[*index]
                    .as_object_mut()
                    .expect("coarse gate only admits objects");
                // Do not combine stale caller features with a partial new fetch.
                // An omitted response therefore cannot accidentally pass the gate.
                for field in DAILY_FEATURE_FIELDS
                    .iter()
                    .copied()
                    .chain(["daily_source", "daily_quality_flags"])
                {
                    row.remove(field);
                    if let Some(value) = features.get(code).and_then(|feature| feature.get(field)) {
                        row.insert(field.into(), value.clone());
                    }
                }
            }
            success_count = codes
                .iter()
                .filter(|code| {
                    features
                        .get(*code)
                        .is_some_and(|row| row.is_object() && has_features(row, &required))
                })
                .count();
        }
        let mut enriched_request = request.clone();
        enriched_request.rows = rows;
        // This shared final gate checks ALL conditions before any L2 score or
        // truncation. Complete caller-supplied daily features take it as well.
        // Keep the pre-await registry revision: updates during enrichment affect
        // only later runs, never this run's eligibility, scoring or provenance.
        let mut result = self.screen_resolved(&enriched_request, &strategy, market)?;
        result.snapshot_count = request.rows.len();
        result.daily_enriched = attempted;
        result.daily_enrich_count = success_count as i64;
        if attempted {
            result.degradation.push(format!(
                "Daily K-line enrichment attempted {} candidates, succeeded {success_count}",
                codes.len()
            ));
            if success_count < codes.len() {
                result.source_errors.push(format!(
                    "Daily K-line features missing or partial for {} candidates",
                    codes.len() - success_count
                ));
            }
        }
        if omitted > 0 {
            result.degradation.push(format!(
                "Daily candidate limit {limit}: {omitted} candidates omitted before enrichment"
            ));
        }
        Ok(result)
    }
}
