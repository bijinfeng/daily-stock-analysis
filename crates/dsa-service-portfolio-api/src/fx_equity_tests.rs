struct DelayedFxFixture {
    calls: Arc<std::sync::Mutex<Vec<String>>>,
}
#[async_trait::async_trait]
impl market_core::MarketDataProvider for DelayedFxFixture {
    fn id(&self) -> &str {
        "test.delayed.fx"
    }
    fn supports_fx(&self, _: &str, to: &str) -> bool {
        to == "CNY"
    }
    async fn fx_rate(
        &self,
        from: &str,
        to: &str,
        as_of: &str,
    ) -> dsa_plugin_api::Result<Option<market_core::FxRate>> {
        self.calls.lock().unwrap().push(from.into());
        tokio::time::sleep(std::time::Duration::from_secs(6)).await;
        Ok(Some(market_core::FxRate {
            from_currency: from.into(),
            to_currency: to.into(),
            rate: 8.,
            rate_date: as_of.into(),
            source: self.id().into(),
            updated_at: "2026-12-31T12:34:56Z".into(),
        }))
    }
    async fn quote(&self, _: &str) -> dsa_plugin_api::Result<market_core::Quote> {
        unreachable!()
    }
    async fn history(
        &self,
        _: &str,
        _: usize,
    ) -> dsa_plugin_api::Result<Vec<market_core::DailyBar>> {
        unreachable!()
    }
    fn health(&self) -> market_core::ProviderHealth {
        market_core::ProviderHealth {
            id: self.id().into(),
            healthy: true,
            latency_ms: None,
            last_error: None,
        }
    }
}

#[tokio::test(start_paused = true)]
async fn fx_refresh_pairs_share_one_network_budget_without_freshening_expired_pairs() {
    let (state, s, id) = fx_state(0);
    for currency in ["EUR", "GBP", "HKD"] {
        s.record_cash(&serde_json::from_value(serde_json::json!({"account_id":id,"event_date":"2026-01-01","direction":"in","amount":100,"currency":currency})).unwrap()).unwrap();
    }
    for currency in ["EUR", "GBP", "HKD", "USD"] {
        s.db.connection().unwrap().execute("INSERT INTO portfolio_fx_rates(from_currency,to_currency,rate_date,rate,source,is_stale,updated_at) VALUES (?1,'CNY','2026-12-30',7,'old',1,'original')", [currency]).unwrap();
    }
    let registry = Arc::new(MarketRegistry::default());
    let calls = Arc::new(std::sync::Mutex::new(Vec::new()));
    registry.register(Arc::new(DelayedFxFixture {
        calls: calls.clone(),
    }));
    state.extensions.insert_arc(registry);
    let started = tokio::time::Instant::now();
    let (status, v) = call(
        state,
        "POST",
        "/api/v1/portfolio/fx/refresh?as_of=2026-12-31",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{v}");
    assert!(
        started.elapsed() <= std::time::Duration::from_secs(16),
        "elapsed {:?}: {v}",
        started.elapsed()
    );
    assert_eq!(v["pair_count"], 4);
    assert_eq!(v["updated_count"], 2);
    assert_eq!(v["error_count"], 2);
    assert_eq!(v["stale_count"], 2);
    assert_eq!(*calls.lock().unwrap(), ["EUR", "GBP", "HKD"]);
    for pair in v["pairs"].as_array().unwrap().iter().skip(2) {
        assert_eq!(pair["status"], "failed", "{pair}");
        assert!(
            pair["error"].as_str().unwrap().contains("timed out"),
            "{pair}"
        );
        assert!(pair["rate"].is_null());
    }
    for currency in ["HKD", "USD"] {
        let row: (i64, f64, String, i64, String) = s.db.connection().unwrap().query_row(
            "SELECT count(*),rate,source,is_stale,updated_at FROM portfolio_fx_rates WHERE from_currency=?1", [currency],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))).unwrap();
        assert_eq!(row, (1, 7., "old".into(), 1, "original".into()));
    }
}

struct FxFixture {
    mode: u8,
}
#[async_trait::async_trait]
impl market_core::MarketDataProvider for FxFixture {
    fn id(&self) -> &str {
        "test.fx"
    }
    async fn quote(&self, _: &str) -> dsa_plugin_api::Result<market_core::Quote> {
        unreachable!("FX must not query stock symbols")
    }
    async fn history(
        &self,
        _: &str,
        _: usize,
    ) -> dsa_plugin_api::Result<Vec<market_core::DailyBar>> {
        unreachable!()
    }
    fn health(&self) -> market_core::ProviderHealth {
        market_core::ProviderHealth {
            id: self.id().into(),
            healthy: true,
            latency_ms: None,
            last_error: None,
        }
    }
    fn supports(&self, _: &str, _: market_core::ProviderOperation) -> bool {
        false
    }
    fn supports_fx(&self, from: &str, to: &str) -> bool {
        if self.mode == 9 {
            from == "CNY" && to == "USD"
        } else {
            from == "USD" && to == "CNY"
        }
    }
    async fn fx_rate(
        &self,
        from: &str,
        to: &str,
        as_of: &str,
    ) -> dsa_plugin_api::Result<Option<market_core::FxRate>> {
        if self.mode == 1 {
            return Err(dsa_plugin_api::PluginError::MissingProvision {
                plugin: "test.fx".into(),
                provision: "offline".into(),
            });
        }
        Ok(Some(market_core::FxRate {
            from_currency: if self.mode == 7 {
                "EUR".into()
            } else {
                from.into()
            },
            to_currency: to.into(),
            rate: match self.mode {
                2 => 0.,
                3 => -1.,
                4 => f64::NAN,
                9 => 0.125,
                _ => 8.,
            },
            rate_date: match self.mode {
                5 => "2027-01-01",
                8 => "2026-12-29",
                _ => as_of,
            }
            .into(),
            source: "test.fx".into(),
            updated_at: if self.mode == 6 {
                ""
            } else {
                "2026-12-31T12:34:56Z"
            }
            .into(),
        }))
    }
}
fn fx_state(mode: u8) -> (Arc<ApiState>, PortfolioService, i64) {
    let state = state(true);
    let s = service(&state).unwrap();
    let a = s
        .create_account(&AccountInput {
            name: Some("FX".into()),
            ..Default::default()
        })
        .unwrap();
    s.record_cash(&serde_json::from_value(serde_json::json!({"account_id":a.id,"event_date":"2026-01-01","direction":"in","amount":100,"currency":"USD"})).unwrap()).unwrap();
    dsa_service_config::save_system_config(
        &s.db,
        &BTreeMap::from([("portfolio_fx_refresh_enabled".into(), Value::Bool(true))]),
    )
    .unwrap();
    let registry = Arc::new(MarketRegistry::default());
    registry.register(Arc::new(FxFixture { mode }));
    state.extensions.insert_arc(registry);
    (state, s, a.id)
}
#[tokio::test(start_paused = true)]
async fn disabled_fx_refresh_and_disabled_provider_do_not_call_network() {
    let (state, s, _) = fx_state(0);
    let registry = Arc::new(MarketRegistry::default());
    let calls = Arc::new(std::sync::Mutex::new(Vec::new()));
    registry.register(Arc::new(DelayedFxFixture {
        calls: calls.clone(),
    }));
    registry.set_enabled("test.delayed.fx", false);
    state.extensions.insert_arc(registry.clone());
    let (_, v) = call(
        state.clone(),
        "POST",
        "/api/v1/portfolio/fx/refresh?as_of=2026-12-31",
        None,
    )
    .await;
    assert_eq!(v["pairs"][0]["status"], "unsupported");
    registry.set_enabled("test.delayed.fx", true);
    dsa_service_config::save_system_config(
        &s.db,
        &BTreeMap::from([("portfolio_fx_refresh_enabled".into(), Value::Bool(false))]),
    )
    .unwrap();
    let (_, v) = call(
        state,
        "POST",
        "/api/v1/portfolio/fx/refresh?as_of=2026-12-31",
        None,
    )
    .await;
    assert_eq!(v["pairs"][0]["status"], "disabled");
    assert!(calls.lock().unwrap().is_empty());
    let count: i64 =
        s.db.connection()
            .unwrap()
            .query_row("SELECT count(*) FROM portfolio_fx_rates", [], |r| r.get(0))
            .unwrap();
    assert_eq!(count, 0);
}

#[tokio::test]
async fn fx_and_stock_freshness_contracts_preserve_independent_sources_and_times() {
    use market_core::HistoryStore;
    let (state, s, _) = fx_state(8);
    let registry = Arc::new(MarketRegistry::default());
    registry.register(Arc::new(LiveQuoteStub));
    // Stock capability never opts a provider into FX or invokes its stock methods for FX.
    assert!(matches!(
        registry.lookup_fx("USD", "CNY", "2026-12-31").await,
        market_core::FxLookup::Unsupported
    ));
    registry.register(Arc::new(FxFixture { mode: 8 }));
    let store = Arc::new(market_core::SqliteHistoryStore::new(s.db.clone()));
    store
        .save_with_fetched_at(
            &[market_core::DailyBar {
                symbol: "AAPL".into(),
                trade_date: "2026-12-28".into(),
                open: 10.,
                high: 10.,
                low: 10.,
                close: 10.,
                volume: 1.,
                amount: None,
                source: "stock.history.fixture".into(),
                prev_close: None,
            }],
            Some(1234),
        )
        .unwrap();
    registry.attach_history_store(store.clone());
    state.extensions.insert_arc(registry.clone());
    let quote = registry.lookup_quote_with_metadata("AAPL").await.unwrap();
    assert_eq!(quote.data.source, "stub.live");
    assert_eq!(quote.data.as_of, "2026-12-31 13:22:43");
    assert_eq!(quote.freshness.source, "stub.live");
    assert!(quote.freshness.fetched_at.is_some());
    assert!(!quote.freshness.stale);
    let hit = registry.lookup_quote_with_metadata("AAPL").await.unwrap();
    assert_eq!(hit.freshness.cache, "memory");
    assert_eq!(hit.freshness.fetched_at, quote.freshness.fetched_at);
    let history = registry
        .lookup_history_with_metadata("AAPL", 30)
        .await
        .unwrap();
    assert_eq!(history.data[0].trade_date, "2026-12-28");
    assert_eq!(history.freshness.source, "stock.history.fixture");
    assert_eq!(history.freshness.cache, "sqlite");
    assert_eq!(history.freshness.fetched_at, Some(1234));
    assert!(history.freshness.stale);
    let (_, v) = call(
        state,
        "POST",
        "/api/v1/portfolio/fx/refresh?as_of=2026-12-31",
        None,
    )
    .await;
    assert_eq!(v["pairs"][0]["status"], "updated_stale");
    let row: (String, String, String) =
        s.db.connection()
            .unwrap()
            .query_row(
                "SELECT rate_date,source,updated_at FROM portfolio_fx_rates",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
    assert_eq!(
        row,
        (
            "2026-12-29".into(),
            "test.fx".into(),
            "2026-12-31T12:34:56Z".into()
        )
    );
    assert_eq!(
        store.load_snapshot("AAPL", 30).unwrap().fetched_at,
        Some(1234)
    );
}

#[tokio::test]
async fn fx_refresh_discovers_cash_pairs_after_an_unsupported_currency() {
    let (state, s, id) = fx_state(0);
    s.record_cash(&serde_json::from_value(serde_json::json!({"account_id":id,"event_date":"2026-01-01","direction":"in","amount":50,"currency":"EUR"})).unwrap()).unwrap();
    let (status, v) = call(
        state,
        "POST",
        "/api/v1/portfolio/fx/refresh?as_of=2026-12-31",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{v}");
    assert_eq!(v["pair_count"], 2, "{v}");
    assert_eq!(v["pairs"][0]["from_currency"], "EUR");
    assert_eq!(v["pairs"][0]["status"], "unsupported");
    assert_eq!(v["pairs"][1]["from_currency"], "USD");
    assert_eq!(v["pairs"][1]["status"], "updated");
    assert_eq!(v["updated_count"], 1);
    let incomplete = s
        .snapshot(Some(id), "2026-12-31".parse().unwrap(), "fifo")
        .unwrap();
    assert_eq!(incomplete.total_equity, None);
    assert_eq!(incomplete.accounts[0].fx_rates.len(), 2);
    assert_eq!(incomplete.accounts[0].fx_rates[1].rate, Some(8.));
    s.db.connection().unwrap().execute("INSERT INTO portfolio_fx_rates(from_currency,to_currency,rate_date,rate,source,is_stale) VALUES ('EUR','CNY','2026-12-31',9,'fixture',0)", []).unwrap();
    let complete = s
        .snapshot(Some(id), "2026-12-31".parse().unwrap(), "fifo")
        .unwrap();
    assert_eq!(complete.total_equity, Some(1250.));
    assert_eq!(complete.data_quality, "ok");
}

#[tokio::test]
async fn fx_success_is_persisted_once_with_actual_metadata_and_inverse_support() {
    for mode in [0, 8, 9] {
        let (state, s, id) = fx_state(mode);
        for _ in 0..2 {
            let (status, v) = call(
                state.clone(),
                "POST",
                "/api/v1/portfolio/fx/refresh?as_of=2026-12-31",
                None,
            )
            .await;
            assert_eq!(status, StatusCode::OK, "{v}");
            assert_eq!(v["updated_count"], 1, "mode={mode}: {v}");
            assert_eq!(v["stale_count"], if mode == 8 { 1 } else { 0 });
        }
        let row: (i64, f64, String, String, String, i64) = s
            .db
            .connection()
            .unwrap()
            .query_row(
                "SELECT count(*),rate,rate_date,source,updated_at,is_stale FROM portfolio_fx_rates",
                [],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                    ))
                },
            )
            .unwrap();
        assert_eq!(row.0, 1);
        assert_eq!(row.1, if mode == 9 { 0.125 } else { 8. });
        assert_eq!(
            row.2,
            if mode == 8 {
                "2026-12-29"
            } else {
                "2026-12-31"
            }
        );
        assert_eq!(row.3, "test.fx");
        assert_eq!(row.4, "2026-12-31T12:34:56Z");
        // Cache staleness describes the observation, not its age at refresh time.
        assert_eq!(row.5, 0);
        assert_eq!(
            s.snapshot(Some(id), "2026-12-31".parse().unwrap(), "fifo")
                .unwrap()
                .total_equity,
            Some(800.)
        );
    }
}
#[tokio::test]
async fn late_fx_refresh_does_not_poison_the_actual_observation_date() {
    for existing_fresh_row in [false, true] {
        let (state, s, id) = fx_state(8);
        if existing_fresh_row {
            s.db.connection().unwrap().execute("INSERT INTO portfolio_fx_rates(from_currency,to_currency,rate_date,rate,source,is_stale,updated_at) VALUES ('USD','CNY','2026-12-29',7,'earlier',0,'original')", []).unwrap();
        }
        let (_, v) = call(
            state,
            "POST",
            "/api/v1/portfolio/fx/refresh?as_of=2026-12-31",
            None,
        )
        .await;
        assert_eq!(v["pairs"][0]["status"], "updated_stale", "{v}");
        assert_eq!(v["stale_count"], 1);
        let history = s
            .equity_history(Some(id), "2026-12-31".parse().unwrap(), "fifo")
            .unwrap();
        let observation = &history.points[177];
        assert_eq!(observation.as_of, "2026-12-29");
        assert_eq!(observation.total_equity, Some(800.));
        assert_eq!(
            observation.data_quality, "ok",
            "existing row={existing_fresh_row}"
        );
        let fx = serde_json::to_value(&observation.accounts[0].fx_rates[0]).unwrap();
        assert_eq!(fx["stale"], false);
        assert_eq!(fx["date"], "2026-12-29");
        assert_eq!(fx["source"], "test.fx");
        assert_eq!(fx["updated_at"], "2026-12-31T12:34:56Z");
        assert_eq!(fx["quoted_rate"], 8.);
        assert_eq!(history.points[179].data_quality, "stale");
        assert!(history.points[179].accounts[0].fx_stale);
    }
}

#[tokio::test]
async fn fx_failed_invalid_and_disabled_provider_never_freshen_stale_cache() {
    for mode in 1..=7 {
        let (state, s, _) = fx_state(mode);
        s.db.connection().unwrap().execute("INSERT INTO portfolio_fx_rates(from_currency,to_currency,rate_date,rate,source,is_stale,updated_at) VALUES ('USD','CNY','2026-12-30',7,'old',1,'original')",[]).unwrap();
        let (_, v) = call(
            state.clone(),
            "POST",
            "/api/v1/portfolio/fx/refresh?as_of=2026-12-31",
            None,
        )
        .await;
        assert_eq!(v["error_count"], 1, "{v}");
        assert_eq!(v["updated_count"], 0);
        assert_eq!(v["pairs"][0]["status"], "failed");
        let row: (i64, f64, i64, String) =
            s.db.connection()
                .unwrap()
                .query_row(
                    "SELECT count(*),rate,is_stale,updated_at FROM portfolio_fx_rates",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .unwrap();
        assert_eq!(row, (1, 7., 1, "original".into()));
        state
            .extension::<MarketRegistry>()
            .unwrap()
            .set_enabled("test.fx", false);
        let (_, v) = call(
            state,
            "POST",
            "/api/v1/portfolio/fx/refresh?as_of=2026-12-31",
            None,
        )
        .await;
        assert_eq!(v["pairs"][0]["status"], "unsupported");
    }
}
#[tokio::test]
async fn live_price_preserves_actual_provider_date_and_timestamp() {
    let state = state(true);
    let s = service(&state).unwrap();
    let a = s
        .create_account(&AccountInput {
            name: Some("Live".into()),
            ..Default::default()
        })
        .unwrap();
    s.record_trade(&serde_json::from_value(serde_json::json!({"account_id":a.id,"symbol":"600036","trade_date":"2026-01-01","side":"buy","quantity":1,"price":40})).unwrap()).unwrap();
    let registry = Arc::new(MarketRegistry::default());
    registry.register(Arc::new(LiveQuoteStub));
    state.extensions.insert_arc(registry);
    let (_, v) = call(state, "GET", "/api/v1/portfolio/snapshot", None).await;
    let p = &v["accounts"][0]["positions"][0];
    assert_eq!(p["price_date"], "2026-12-31");
    assert_eq!(p["price_provider"], "stub.live");
    assert_eq!(p["price_timestamp"], "2026-12-31 13:22:43");
}
#[tokio::test]
async fn enabled_fx_refresh_cannot_count_cache_as_success_and_includes_external_cash() {
    let state = state(true);
    let service = service(&state).unwrap();
    let a = service
        .create_account(&AccountInput {
            name: Some("FX".into()),
            ..Default::default()
        })
        .unwrap();
    service.record_cash(&serde_json::from_value(serde_json::json!({"account_id":a.id,"event_date":"2026-01-01","direction":"in","amount":100,"currency":"USD"})).unwrap()).unwrap();
    dsa_service_config::save_system_config(
        &service.db,
        &BTreeMap::from([("portfolio_fx_refresh_enabled".into(), Value::Bool(true))]),
    )
    .unwrap();
    service.db.connection().unwrap().execute("INSERT INTO portfolio_fx_rates(from_currency,to_currency,rate_date,rate,source,is_stale,updated_at) VALUES ('USD','CNY','2026-12-31',7,'old',0,'original')",[]).unwrap();
    let registry = Arc::new(MarketRegistry::default());
    registry.register(Arc::new(LiveQuoteStub));
    state.extensions.insert_arc(registry);
    let (status, v) = call(
        state,
        "POST",
        "/api/v1/portfolio/fx/refresh?as_of=2026-12-31",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(v["pair_count"], 1);
    assert_eq!(v["updated_count"], 0);
    assert_eq!(v["pairs"][0]["status"], "unsupported");
    let row: (f64, String) = service
        .db
        .connection()
        .unwrap()
        .query_row("SELECT rate,updated_at FROM portfolio_fx_rates", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .unwrap();
    assert_eq!(row, (7., "original".into()));
}
#[tokio::test]
async fn equity_history_reads_the_real_normalized_history_store_for_cn_hk_and_us() {
    use market_core::HistoryStore;
    for (trade_symbol, cached_symbol, market, currency, stored_code) in [
        ("600519.SH", "600519.SH", "cn", "CNY", "600519"),
        ("600519", "600519.SH", "cn", "CNY", "600519"),
        ("00700", "700.HK", "hk", "HKD", "HK00700"),
        ("BRK.B", "BRK.B", "us", "USD", "BRK.B"),
    ] {
        let state = state(true);
        let s = service(&state).unwrap();
        let a = s
            .create_account(&AccountInput {
                name: Some("Cache".into()),
                base_currency: Some(currency.into()),
                market: Some(market.into()),
                ..Default::default()
            })
            .unwrap();
        s.record_trade(&serde_json::from_value(serde_json::json!({"account_id":a.id,"symbol":trade_symbol,"trade_date":"2026-12-29","side":"buy","quantity":1,"price":10,"currency":currency,"market":market})).unwrap()).unwrap();
        let store = market_core::SqliteHistoryStore::new(s.db.clone());
        let bars: Vec<_> = [("2026-12-29", 12.), ("2027-01-01", 999.)]
            .into_iter()
            .map(|(day, close)| market_core::DailyBar {
                symbol: cached_symbol.into(),
                trade_date: day.into(),
                open: close,
                high: close,
                low: close,
                close,
                volume: 1.,
                amount: None,
                source: "real.cache".into(),
                prev_close: None,
            })
            .collect();
        store.save(&bars).unwrap();
        let loaded = store.load(cached_symbol, 2).unwrap();
        assert_eq!(loaded[0].symbol, stored_code);
        let uri = format!(
            "/api/v1/portfolio/equity-history?account_id={}&as_of=2026-12-31",
            a.id
        );
        let (status, v) = call(state, "GET", &uri, None).await;
        assert_eq!(status, StatusCode::OK, "{v}");
        let p = &v["points"][177]["accounts"][0]["positions"][0];
        assert_eq!(
            p["price_available"], true,
            "trade={trade_symbol}, stored={stored_code}: {p}"
        );
        assert_eq!(p["last_price"], 12.);
        assert_eq!(p["price_date"], "2026-12-29");
        assert_eq!(p["price_source"], "real.cache");
        assert_eq!(v["points"][177]["data_quality"], "ok");
        assert_eq!(
            v["points"][179]["accounts"][0]["positions"][0]["last_price"],
            12.
        );
    }
}

#[tokio::test]
async fn equity_history_route_replays_180_dates_and_backdated_edits_without_future_events() {
    let state = state(true);
    let s = service(&state).unwrap();
    let a = s
        .create_account(&AccountInput {
            name: Some("History".into()),
            base_currency: Some("USD".into()),
            ..Default::default()
        })
        .unwrap();
    for (day, amount) in [("2026-01-01", 1000.), ("2027-01-01", 9999.)] {
        s.record_cash(&serde_json::from_value(serde_json::json!({"account_id":a.id,"event_date":day,"direction":"in","amount":amount,"currency":"USD"})).unwrap()).unwrap();
    }
    let uri = format!(
        "/api/v1/portfolio/equity-history?account_id={}&as_of=2026-12-31&cost_method=avg",
        a.id
    );
    let (status, v) = call(state.clone(), "GET", &uri, None).await;
    assert_eq!(status, StatusCode::OK, "{v}");
    let points = v["points"].as_array().unwrap();
    assert_eq!(points.len(), 180);
    assert_eq!(points[0]["as_of"], "2026-07-05");
    assert_eq!(points[179]["as_of"], "2026-12-31");
    assert_eq!(points[0]["currency"], "USD");
    assert_eq!(points[179]["total_equity"], 1000.);
    assert_eq!(points[0]["accounts"][0]["account_id"], a.id);
    assert_eq!(points[0]["accounts"][0]["cost_method"], "avg");
    let trade=s.record_trade(&serde_json::from_value(serde_json::json!({"account_id":a.id,"symbol":"AAPL","trade_date":"2026-06-01","side":"buy","quantity":1,"price":100,"currency":"USD","market":"us"})).unwrap()).unwrap();
    let (_, gap) = call(state.clone(), "GET", &uri, None).await;
    assert_eq!(gap["points"][0]["data_quality"], "incomplete");
    assert!(gap["points"][0]["total_equity"].is_null());
    s.db.connection().unwrap().execute("INSERT INTO stock_daily(code,date,close,data_source) VALUES ('AAPL','2026-07-06',120,'fixture'),('AAPL','2027-01-01',9999,'future')",[]).unwrap();
    let (_, priced) = call(state.clone(), "GET", &uri, None).await;
    assert!(priced["points"][0]["total_equity"].is_null());
    assert_eq!(priced["points"][1]["total_equity"], 1020.);
    assert_eq!(priced["points"][179]["total_equity"], 1020.);
    assert_eq!(
        priced["points"][179]["accounts"][0]["positions"][0]["price_date"],
        "2026-07-06"
    );
    s.delete_trade(trade).unwrap();
    let (_, deleted) = call(state.clone(), "GET", &uri, None).await;
    assert_eq!(deleted["points"][0]["total_equity"], 1000.);
    s.update_account(
        a.id,
        &AccountPatch {
            base_currency: Some(Some("CNY".into())),
            ..Default::default()
        },
    )
    .unwrap();
    let (_, rebased) = call(state, "GET", &uri, None).await;
    assert_eq!(rebased["points"][0]["currency"], "CNY");
    assert!(rebased["points"][0]["total_equity"].is_null());
}
