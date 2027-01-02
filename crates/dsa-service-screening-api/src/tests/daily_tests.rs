use super::*;
use screening_core::daily::{DailyFeatureFuture, DailyFeatureProvider};
use std::collections::BTreeMap;
use std::sync::Mutex;
use std::time::Duration;

fn snapshot(code: &str) -> Value {
    json!({"code": code, "name": "Example", "price": 10,
        "amount": 100_000_000, "turnover_rate": 2, "change_pct": 0})
}

fn features() -> Value {
    json!({"ma_bullish": true, "price_above_ma20": true, "signal_score": 70,
        "volume_ratio_20d": 1, "pullback_to_ma20_pct": 2,
        "volatility_20d_pct": 20, "max_drawdown_20d_pct": -5, "atr_20_pct": 3,
        "daily_source": "local-mock"})
}

struct LocalDaily {
    response: Result<BTreeMap<String, Value>, String>,
    pending: bool,
    calls: Mutex<Vec<Vec<String>>>,
}

impl DailyFeatureProvider for LocalDaily {
    fn enrich<'a>(&'a self, market: &'a str, codes: &'a [String]) -> DailyFeatureFuture<'a> {
        assert_eq!(market, "cn");
        self.calls.lock().unwrap().push(codes.to_vec());
        Box::pin(async move {
            if self.pending {
                std::future::pending::<()>().await;
            }
            self.response.clone()
        })
    }
}

fn attach(
    response: Result<BTreeMap<String, Value>, String>,
    pending: bool,
    limit: usize,
) -> (Arc<ApiState>, Arc<LocalDaily>) {
    let state = state(true);
    let provider = Arc::new(LocalDaily {
        response,
        pending,
        calls: Mutex::new(vec![]),
    });
    state.extensions.insert(DailyEnrichment {
        provider: provider.clone(),
        max_candidates: limit,
        timeout: Duration::from_millis(10),
    });
    (state, provider)
}

fn rows_request(rows: Vec<Value>) -> Value {
    json!({"strategy": "shrink_pullback", "market": "cn", "max_results": 1,
        "risk_enabled": false, "portfolio_diversity_enabled": false, "rows": rows})
}

fn assert_no_writes(state: &ApiState) {
    let service = state.extension::<ScreeningService>().unwrap();
    assert!(screening_core::list_runs(&service, 10).unwrap().is_empty());
    let jobs: i64 = service
        .database
        .connection()
        .unwrap()
        .query_row("SELECT count(*) FROM dsa_jobs", [], |row| row.get(0))
        .unwrap();
    assert_eq!(jobs, 0);
}

#[tokio::test]
async fn both_write_paths_enrich_refilter_then_persist_only_eligible_stock() {
    for uri in ["/api/v1/screening/screen", "/api/v1/screening/screen/tasks"] {
        for (field, bad) in [("ma_bullish", json!(false)), ("signal_score", json!(64))] {
            let mut rejected = features();
            rejected[field] = bad;
            let (state, provider) = attach(
                Ok(BTreeMap::from([
                    ("600001".into(), rejected),
                    ("600002".into(), features()),
                ])),
                false,
                80,
            );
            let (status, body) = call(
                state.clone(),
                "POST",
                uri,
                Some(rows_request(vec![snapshot("600001"), snapshot("600002")])),
            )
            .await;
            assert!(status.is_success(), "{status}: {body}");
            let service = state.extension::<ScreeningService>().unwrap();
            let run = screening_core::get_run(&service, body["run_id"].as_str().unwrap())
                .unwrap()
                .unwrap();
            assert_eq!(run.candidate_count, 1, "{uri}: {field}");
            let result = run.result.unwrap();
            assert_eq!(result.after_filter_count, 1);
            assert_eq!(result.snapshot_count, 2);
            assert_eq!(result.picks.len(), 1);
            assert_eq!(result.picks[0].code, "600002");
            assert_eq!(result.picks[0].signal_score, Some(70.0));
            assert_eq!(result.picks[0].daily_source, "local-mock");
            assert!(result.daily_enriched);
            assert_eq!(result.daily_enrich_count, 2);
            assert_eq!(
                *provider.calls.lock().unwrap(),
                vec![vec!["600001", "600002"]]
            );
            if uri.ends_with("tasks") {
                let (_, task) = call(
                    state,
                    "GET",
                    &format!(
                        "/api/v1/screening/screen/tasks/{}",
                        body["task_id"].as_str().unwrap()
                    ),
                    None,
                )
                .await;
                assert_eq!(task["result"]["picks"][0]["code"], "600002");
            }
        }
    }
}

#[tokio::test]
async fn missing_partial_or_invalid_daily_features_cannot_be_successful_candidates() {
    for (response, expected) in [
        (BTreeMap::new(), 0),
        (
            BTreeMap::from([
                ("600001".into(), json!({"ma_bullish": true})),
                ("600002".into(), features()),
                ("999999".into(), features()), // unrequested identity must never enter picks
            ]),
            1,
        ),
    ] {
        let (state, _) = attach(Ok(response), false, 80);
        let (status, body) = call(
            state.clone(),
            "POST",
            "/api/v1/screening/screen",
            Some(rows_request(vec![snapshot("600001"), snapshot("600002")])),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let picks = body["picks"].as_array().unwrap();
        assert_eq!(picks.len(), expected);
        assert!(picks.iter().all(|pick| pick["code"] == "600002"));
        let runs =
            screening_core::list_runs(&state.extension::<ScreeningService>().unwrap(), 10).unwrap();
        assert_eq!(runs[0].candidate_count, picks.len() as i64);
    }
}

#[tokio::test]
async fn enrichment_error_timeout_or_missing_adapter_produces_zero_writes() {
    for uri in ["/api/v1/screening/screen", "/api/v1/screening/screen/tasks"] {
        let (failed, _) = attach(Err("local fetch failed".into()), false, 80);
        let (timeout, _) = attach(Ok(BTreeMap::new()), true, 80);
        for state in [failed, timeout, state(true)] {
            let (status, body) = call(
                state.clone(),
                "POST",
                uri,
                Some(rows_request(vec![snapshot("600001")])),
            )
            .await;
            assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
            assert_no_writes(&state);
        }
    }
}

#[tokio::test]
async fn enrichment_pool_is_bounded_before_output_limit_not_truncated_to_one_pick() {
    let (state, provider) = attach(
        Ok(BTreeMap::from([
            ("600001".into(), features()),
            ("600002".into(), features()),
            ("600003".into(), features()),
        ])),
        false,
        2,
    );
    let (status, body) = call(
        state,
        "POST",
        "/api/v1/screening/screen",
        Some(rows_request(vec![
            snapshot("600001"),
            snapshot("600002"),
            snapshot("600003"),
        ])),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        *provider.calls.lock().unwrap(),
        vec![vec!["600001", "600002"]]
    );
    assert_eq!(body["picks"].as_array().unwrap().len(), 1);
    assert_eq!(body["after_filter_count"], 2);
    assert_eq!(body["daily_enrich_count"], 2);
    assert!(
        body["degradation"]
            .as_array()
            .unwrap()
            .iter()
            .any(|note| note.as_str().unwrap().contains("1 candidates omitted"))
    );
}

#[tokio::test]
async fn complete_supplied_rows_do_not_consume_or_get_cut_by_the_fetch_budget() {
    let (state, provider) = attach(
        Ok(BTreeMap::from([
            ("600001".into(), features()),
            ("600002".into(), features()),
        ])),
        false,
        1,
    );
    let mut supplied_bad = snapshot("600003");
    supplied_bad
        .as_object_mut()
        .unwrap()
        .extend(features().as_object().unwrap().clone());
    supplied_bad["ma_bullish"] = json!(false);
    let mut supplied_good = snapshot("600004");
    supplied_good
        .as_object_mut()
        .unwrap()
        .extend(features().as_object().unwrap().clone());
    let mut body = rows_request(vec![
        snapshot("600001"),
        snapshot("600002"),
        supplied_bad,
        supplied_good,
    ]);
    body["max_results"] = json!(5);
    let (status, body) = call(state, "POST", "/api/v1/screening/screen", Some(body)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let mut codes: Vec<_> = body["picks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|pick| pick["code"].as_str().unwrap())
        .collect();
    codes.sort();
    assert_eq!(codes, vec!["600001", "600004"]);
    assert_eq!(body["after_filter_count"], 2);
    assert_eq!(body["snapshot_count"], 4);
    assert_eq!(*provider.calls.lock().unwrap(), vec![vec!["600001"]]);
}

#[tokio::test]
async fn invalid_analyzers_are_rejected_before_missing_or_pending_provider_work() {
    let (pending, provider) = attach(Ok(BTreeMap::new()), true, 80);
    for state in [state(true), pending] {
        let mut body = rows_request(vec![snapshot("600001")]);
        body["post_analyzers"] = json!(["unsupported"]);
        let (status, body) = call(
            state.clone(),
            "POST",
            "/api/v1/screening/screen",
            Some(body),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert_eq!(body["error"], "screening_invalid_request");
        assert_no_writes(&state);
    }
    assert!(provider.calls.lock().unwrap().is_empty());
}

#[tokio::test]
async fn full_supplied_features_are_rechecked_without_fetching() {
    let (state, provider) = attach(Err("must not call".into()), false, 80);
    let mut good = snapshot("600002");
    good.as_object_mut()
        .unwrap()
        .extend(features().as_object().unwrap().clone());
    let mut bad = good.clone();
    bad["code"] = json!("600001");
    bad["ma_bullish"] = json!(false);
    let (status, body) = call(
        state,
        "POST",
        "/api/v1/screening/screen",
        Some(rows_request(vec![bad, good])),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["after_filter_count"], 1);
    assert_eq!(body["picks"][0]["code"], "600002");
    assert_eq!(body["daily_enriched"], false);
    assert!(provider.calls.lock().unwrap().is_empty());
}

#[tokio::test]
async fn partial_response_does_not_reuse_stale_daily_values_or_overwrite_snapshot_identity() {
    let mut stale = snapshot("600001");
    stale
        .as_object_mut()
        .unwrap()
        .extend(features().as_object().unwrap().clone());
    stale["atr_20_pct"] = Value::Null; // forces a fetch; stale remaining features must be cleared
    let mut poisoned = features();
    poisoned["code"] = json!("999999");
    poisoned["amount"] = json!(0);
    poisoned["name"] = json!("ST Injected");
    let (state, _) = attach(
        Ok(BTreeMap::from([
            ("600001".into(), json!({"atr_20_pct": 3})),
            ("600002".into(), poisoned),
        ])),
        false,
        80,
    );
    let (status, body) = call(
        state,
        "POST",
        "/api/v1/screening/screen",
        Some(rows_request(vec![stale, snapshot("600002")])),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["after_filter_count"], 1);
    assert_eq!(body["picks"][0]["code"], "600002");
    assert_eq!(body["picks"][0]["amount"], 100_000_000.0);
    assert_eq!(body["picks"][0]["name"], "Example");
}
