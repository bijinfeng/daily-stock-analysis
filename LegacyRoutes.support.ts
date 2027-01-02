import { API, researchRoutes } from "./VisualResearchPages.support";

/** Empty local page data: routing tests exercise the actual App without a
 * backend, credentials, or coupling to page business behavior. */
export function legacyRoutes(login = false) {
  return {
    ...researchRoutes(login),
    [`GET ${API}/api/v1/agent/strategies`]: { body: { strategies: [], default_strategy_id: "" } },
    [`GET ${API}/api/v1/agent/skills`]: { body: { skills: [], default_skill_id: "" } },
    [`GET ${API}/api/v1/agent/chat/sessions?limit=50`]: { body: { sessions: [] } },
    [`GET ${API}/api/v1/backtest/strategies`]: { body: { strategies: [] } },
    [`GET ${API}/api/v1/backtest/performance`]: { body: { total: 0 } },
    [`GET ${API}/api/v1/backtest/results?page=1&limit=20`]: { body: { total: 0, page: 1, limit: 20, items: [] } },
    [`GET ${API}/api/v1/screening/strategies`]: { body: { strategies: [] } },
    [`GET ${API}/api/v1/screening/views`]: { body: { views: [] } },
    [`GET ${API}/api/v1/screening/status`]: { body: { enabled: true, available: true, engine: "fixture", contract_version: "v1", strategy_count: 0, supported_markets: [], runs_persisted: 0 } },
    [`GET ${API}/api/v1/screening/hotspots?top=10`]: { body: { enabled: true, provider_used: "fixture", hotspot_count: 0, hotspots: [], message: "" } },
    [`GET ${API}/api/v1/screening/history?limit=20`]: { body: { runs: [] } },
    [`GET ${API}/api/v1/decision-signals?page=1&page_size=12`]: { body: { items: [], total: 0, page: 1, page_size: 12 } },
    [`GET ${API}/api/v1/decision-signals/outcomes/stats`]: { body: { total: 0, completed: 0, unable: 0, hit: 0, miss: 0, neutral: 0, hit_rate_pct: null, avg_stock_return_pct: null } },
  };
}
