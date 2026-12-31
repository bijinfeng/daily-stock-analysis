// Necessary domain fixtures copied from App.test.tsx; no test registration import.
import type { StubResponse } from "nsh/test";
import { API } from "./VisualResearchPages.support";
const screeningStrategy = {
  name: "dual_low",
  display_name: "双低选股",
  description: "偏稳健的低估值筛选策略，叠加当日活跃度与形态确认。",
  version: "1.2",
  category: "value",
  tags: ["value", "defensive"],
  market_scope: ["cn"],
  analysis_skills: ["rsi_mean_reversion"],
  requires_daily_features: true,
  data_requirements: ["snapshot"],
  required_snapshot_fields: ["name", "amount", "price", "total_mv", "pe_ratio", "pb_ratio", "change_pct"],
  required_daily_fields: [],
  active_filters: ["exclude_st", "amount_min", "pe_ttm_min", "pb_max"],
  factor_weights: [
    ["value", 0.34],
    ["stability", 0.20],
    ["momentum", 0.10],
  ],
  profile_keys: {},
  style: {
    risk_profile: "defensive",
    holding_period: "watchlist",
    execution_style: "mean_reversion",
    market_regime: ["range_bound"],
    capital_profile: "medium_liquidity",
    ui_badge: "价值",
  },
};

export const screeningCheck = {
  strategy: "dual_low",
  strategy_version: "1.2",
  market: "cn",
  provenance: "supplied_snapshot",
  passed: false,
  checks: [
    {
      filter: "pe_ttm_max",
      field: "pe_ttm",
      source_field: "pe_ratio",
      threshold: 15,
      current_value: 8,
      status: "pass",
      passed: true,
      missing_reason: null,
    },
    {
      filter: "pb_max",
      field: "pb",
      source_field: "pb_ratio",
      threshold: 2,
      current_value: 2.4,
      status: "fail",
      passed: false,
      missing_reason: null,
    },
  ],
};

const screeningPick = {
  rank: 1,
  code: "600001",
  name: "示例银行",
  final_score: 82.5,
  screen_score: 80.2,
  llm_score: null,
  ranking_reason: "估值与稳定性领先",
  risk_summary: "低估值修复",
  price: 10,
  change_pct: 1.5,
  amount: 500000000,
  total_mv: 60000000000,
  turnover_rate: 2.5,
  volume_ratio: 1.3,
  pe_ratio: 6,
  pb_ratio: 0.8,
  industry: "银行",
  concepts: "金融科技",
  risk_score: 20,
  risk_level: "low",
  risk_penalty: 0,
  risk_flags: [],
  excluded_by_risk: false,
  portfolio_penalty: 0,
  portfolio_flags: [],
  post_analysis_status: {},
  post_analysis_summaries: {},
  post_analysis_score_deltas: {},
  post_analysis_tags: [],
  factor_scores: { value: 88.1, stability: 74.2, momentum: 60.5 },
  industry_heat_score: 71,
  concept_heat_score: 40,
  board_heat_state: "",
  board_heat_summary: "银行:rank:3",
  macd_status: "",
  rsi_status: "",
  volume_ratio_20d: 1.1,
  daily_quality_score: 92,
  daily_quality_flags: "",
  daily_source: "",
  llm_confidence: null,
  llm_sector: "",
  llm_theme: "",
  llm_thesis: "",
  llm_risks: [],
  llm_catalysts: [],
};

export const screeningResult = {
  strategy: "dual_low",
  market: "cn",
  strategy_version: "1.2",
  strategy_category: "value",
  analysis_skills: ["rsi_mean_reversion"],
  effective_factor_weights: [
    ["value", 0.34],
    ["stability", 0.20],
  ],
  snapshot_count: 3,
  after_filter_count: 2,
  picks: [screeningPick],
  run_id: "run-1",
  llm_ranked: false,
  ranking_mode: "rule",
  degradation: [],
  snapshot_source: "request",
  source_errors: [],
  post_analyzers: [],
  daily_enriched: false,
  daily_enrich_count: 0,
  risk_enabled: true,
  portfolio_diversity_enabled: true,
  portfolio_concentration_notes: [],
  result_variant_applied: false,
  result_variant_pool_size: 0,
  result_variant_rotated_slots: 0,
};

export const screeningRun = {
  run_id: "run-1",
  strategy: "dual_low",
  market: "cn",
  snapshot_source: "request",
  snapshot_count: 3,
  after_filter_count: 2,
  candidate_count: 1,
  llm_ranked: false,
  daily_enriched: false,
  created_at: "2026-12-28T15:00:00",
  result: screeningResult,
};

export function screeningRoutes(overrides: Record<string, StubResponse> = {}) {
  return {
    [`GET ${API}/api/v1/screening/strategies`]: {
      body: { strategies: [screeningStrategy] },
    },
    [`GET ${API}/api/v1/screening/views`]: { body: { views: [] } },
    [`GET ${API}/api/v1/screening/history?limit=20`]: {
      body: {
        runs: [
          {
            run_id: "run-1",
            strategy: "dual_low",
            market: "cn",
            snapshot_count: 3,
            after_filter_count: 2,
            candidate_count: 1,
            created_at: "2026-12-28T15:00:00",
          },
        ],
      },
    },
    ...overrides,
  };
}

export const dataOverviewFixture = {
  generated_at: "2026-12-30T10:00:00Z",
  providers: [{ id: "tencent", enabled: true, healthy: true, latency_ms: 12, last_error: null }],
  provider_order: ["tencent"],
  cache: { hits: 10, misses: 2 },
  datasets: [{ name: "daily_bars", rows: 1000, from_date: "2026-01-01", to_date: "2026-12-30" }],
  capabilities: { realtime_quote: true, daily_history: true, intraday: false, fundamentals: true, news: true, portfolio: true, screening: true, backtest: true },
};

export const intelligenceSourceFixture = {
  id: 7,
  name: "财联社热门",
  source_type: "rss",
  url: "https://example.com/rss",
  enabled: true,
  scope_type: "market",
  market: "cn",
  last_status: "ok",
};

