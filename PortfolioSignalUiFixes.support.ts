import { open, type StubResponse } from "nsh/test";
import { SERVER_BASE_KEY } from "./src/server-config";
const API = "http://127.0.0.1:8000";
const DIR = "screenshots/fixes-2027-01-01/portfolio-signal";
export const routes: Record<string, StubResponse> = {
  [`GET ${API}/api/v1/auth/status`]: { body: { authEnabled: false, loggedIn: true } },
  [`GET ${API}/api/health`]: { body: { status: "ok", version: "0.1.0", uptimeSeconds: 3600 } },
  [`GET ${API}/api/v1/plugins`]: { body: { statuses: [], startup_order: [] } },
  [`GET ${API}/api/v1/history?limit=5`]: { body: { items: [], total: 0 } },
  [`GET ${API}/api/v1/stocks/watchlist`]: { body: { stock_codes: [] } },
  [`GET ${API}/api/v1/analysis/tasks?limit=20`]: { body: { items: [], total: 0 } },
  [`GET ${API}/api/v1/alerts/rules?page_size=100`]: { body: { items: [], total: 0 } },
  [`GET ${API}/api/v1/agent/status`]: { body: { backend: "rig", available: true, experimental: false, version: "0.1.0" } },
  [`GET ${API}/api/v1/agent/strategies`]: { body: { strategies: [{ id: "bull_trend", name: "趋势多头", description: "识别均线多头排列与回踩买点", category: "技术面" }, { id: "chan_theory", name: "缠论结构", description: "基于缠论识别中枢与买卖点", category: "技术面" }], default_strategy_id: "bull_trend" } },
  [`GET ${API}/api/v1/agent/skills`]: { body: { skills: [] } },
  [`GET ${API}/api/v1/agent/chat/sessions?limit=50`]: { body: { sessions: [{ session_id: "sess-1", title: "茅台趋势分析", message_count: 2, created_at: "2026-12-28T09:30:00", last_active: "2026-12-28T09:35:00" }] } },
};
export async function launch(page: string, colorScheme: "light" | "dark", width: number, height: number) {
  const app = await open("./App.tsx", { platform: "macos", width, height, colorScheme, locale: "zh-CN", storage: { [SERVER_BASE_KEY]: API, "dsa.appearance.v1": colorScheme, "dsa.language.v1": "zh-CN" }, network: routes });
  if (app.shows("label:打开导航")) await app.press("label:打开导航");
  await app.press(`label:${page}`);
  return app;
}

// Fixture copies from App.test.tsx; no imports execute existing tests.
const decisionSignal = {
  id: 11,
  stock_code: "600519",
  stock_name: "贵州茅台",
  market: "cn",
  source_type: "analysis",
  source_agent: null,
  source_report_id: 3,
  trace_id: "trace-1",
  decision_profile: "balanced",
  market_phase: "intraday",
  trigger_source: "manual",
  action: "buy",
  action_label: "买入",
  confidence: 0.72,
  score: 86.5,
  horizon: "5d",
  entry_low: 1700,
  entry_high: 1720,
  stop_loss: 1650,
  target_price: 1850,
  invalidation: "跌破 1650 需要离场",
  watch_conditions: "放量站上 1780",
  reason: "趋势与量能同步改善",
  risk_summary: "追高风险",
  catalyst_summary: "业绩预增",
  evidence: null,
  data_quality_summary: null,
  plan_quality: "complete",
  status: "active",
  expires_at: null,
  created_at: "2026-12-28T14:30:00",
  updated_at: "2026-12-28T14:30:00",
  metadata: null,
};

const signalOutcome = {
  id: 5,
  signal_id: 11,
  horizon: "5d",
  engine_version: "v1",
  eval_status: "completed",
  outcome: "hit",
  direction_expected: "up",
  direction_correct: true,
  unable_reason: null,
  anchor_date: "2026-12-28",
  eval_window_days: 5,
  start_price: 1728,
  end_close: 1800,
  max_high: 1810,
  min_low: 1710,
  stock_return_pct: 4.17,
  action: "buy",
  market: "cn",
  market_phase: "intraday",
  source_type: "analysis",
  source_agent: null,
  plan_quality: "complete",
};

function signalRoutes(overrides: Record<string, unknown> = {}) {
  return {
    [`GET ${API}/api/v1/decision-signals?page=1&page_size=12`]: {
      body: { items: [decisionSignal], total: 1, page: 1, page_size: 12 },
    },
    [`GET ${API}/api/v1/decision-signals/outcomes/stats`]: {
      body: { total: 1, completed: 1, unable: 0, hit: 1, miss: 0, neutral: 0, hit_rate_pct: 100, avg_stock_return_pct: 4.17 },
    },
    [`GET ${API}/api/v1/decision-signals/outcomes?signal_id=11&page_size=50`]: {
      body: { items: [signalOutcome], total: 1, page: 1, page_size: 50 },
    },
    [`GET ${API}/api/v1/decision-signals/11/feedback`]: {
      body: { signal_id: 11, feedback_value: null, reason_code: null, note: null, source: null, created_at: null, updated_at: null },
    },
    ...overrides,
  };
}

const portfolioPosition = {
  symbol: "600519",
  market: "cn",
  currency: "CNY",
  quantity: 100,
  avg_cost: 1600,
  total_cost: 160000,
  last_price: 1728,
  market_value_base: 172800,
  unrealized_pnl_base: 12800,
  unrealized_pnl_pct: 8,
  valuation_currency: "CNY",
  price_source: "tencent",
  price_date: "2026-12-28",
  price_stale: false,
  price_available: true,
};

const portfolioAccount = {
  id: 1,
  owner_id: null,
  name: "华泰主账户",
  broker: "huatai",
  market: "cn",
  base_currency: "CNY",
  is_active: true,
  created_at: "2026-12-28T09:00:00",
  updated_at: "2026-12-28T09:00:00",
};

const portfolioSnapshot = {
  as_of: "2026-12-28",
  cost_method: "fifo",
  currency: "CNY",
  account_count: 1,
  total_cash: 20000,
  total_market_value: 172800,
  total_equity: 192800,
  realized_pnl: 0,
  unrealized_pnl: 12800,
  fee_total: 5,
  tax_total: 0,
  fx_stale: false,
  data_quality: "ok",
  limitations: [],
  accounts: [
    {
      account_id: 1,
      account_name: "华泰主账户",
      owner_id: null,
      broker: "huatai",
      market: "cn",
      base_currency: "CNY",
      as_of: "2026-12-28",
      cost_method: "fifo",
      total_cash: 20000,
      total_market_value: 172800,
      total_equity: 192800,
      realized_pnl: 0,
      unrealized_pnl: 12800,
      fee_total: 5,
      tax_total: 0,
      fx_stale: false,
      positions: [portfolioPosition],
    },
  ],
};

export const portfolioRisk = {
  as_of: "2026-12-28",
  account_id: null,
  cost_method: "fifo",
  currency: "CNY",
  thresholds: { concentration_alert_pct: 50, drawdown_alert_pct: 10, stop_loss_alert_pct: 8 },
  concentration: { triggered: true, alert_pct: 50, items: [{ symbol: "600519", pct: 89.63 }] },
  drawdown: { triggered: false, alert_pct: 10, max_drawdown_pct: 4.2 },
  stop_loss: { triggered: false, alert_pct: 8, items: [{ symbol: "600519", status: "near", drawdown_pct: 3.1 }] },
};

const portfolioTrade = {
  id: 42,
  account_id: 1,
  trade_uid: null,
  symbol: "600519",
  market: "cn",
  currency: "CNY",
  trade_date: "2026-12-01",
  side: "buy",
  quantity: 100,
  price: 1600,
  fee: 5,
  tax: 0,
  note: null,
  created_at: "2026-12-01T10:00:00",
};

function portfolioRoutes(overrides: Record<string, unknown> = {}) {
  return {
    [`GET ${API}/api/v1/portfolio/accounts`]: { body: { accounts: [portfolioAccount] } },
    [`GET ${API}/api/v1/portfolio/snapshot?cost_method=fifo`]: { body: portfolioSnapshot },
    [`GET ${API}/api/v1/portfolio/risk?cost_method=fifo`]: { body: portfolioRisk },
    [`GET ${API}/api/v1/portfolio/trades?page=1&page_size=20`]: {
      body: { items: [portfolioTrade], total: 1, page: 1, page_size: 20 },
    },
    [`GET ${API}/api/v1/portfolio/imports/csv/brokers`]: {
      body: { brokers: [{ broker: "huatai", aliases: ["ht"], display_name: "华泰证券" }] },
    },
    [`GET ${API}/api/v1/portfolio/imports/formats`]: {
      body: {
        formats: [
          { format: "flex", brokers: ["ibkr"], description: "Interactive Brokers Flex 报表" },
          { format: "xlsx", brokers: [], description: "Excel 交易流水" },
          { format: "text", brokers: [], description: "纯文本交易记录" },
        ],
      },
    },
    ...overrides,
  };
}

const backtestStrategies = [
  { id: "ma_cross", label: "均线交叉", description: "快速均线上穿慢速均线买入，下穿卖出" },
  { id: "buy_and_hold", label: "买入持有", description: "首个交易日开盘买入并持有至窗口结束" },
  { id: "rsi_reversion", label: "RSI 均值回归", description: "Wilder RSI 低位买入、高位卖出" },
];

const backtestHistory = {
  stock_code: "600519",
  stock_name: "贵州茅台",
  period: "daily",
  price_adjustment: "qfq",
  ohlc_synthesized: false,
  data: [
    { date: "2026-12-21", open: 1700, high: 1710, low: 1690, close: 1705, volume: 100000, amount: 170000000, change_percent: 0.4 },
    { date: "2026-12-22", open: 1705, high: 1720, low: 1700, close: 1712, volume: 110000, amount: 188000000, change_percent: 0.41 },
    { date: "2026-12-23", open: 1712, high: 1735, low: 1708, close: 1728, volume: 120000, amount: 207000000, change_percent: 0.93 },
  ],
};

const parameterizedResult = {
  symbol: "600519",
  strategy: "ma_cross",
  start_date: "2026-12-21",
  end_date: "2026-12-23",
  params: {
    strategy: "ma_cross",
    fast_period: 5,
    slow_period: 20,
    rsi_period: 14,
    rsi_buy_below: 30,
    rsi_sell_above: 70,
    initial_cash: 100000,
    commission_bps: 3,
    slippage_bps: 2,
    position_pct: 1,
    risk_free_rate_pct: 2,
    symbol: "600519",
  },
  initial_cash: 100000,
  final_equity: 112500,
  total_return_pct: 12.5,
  annualized_return_pct: 18.25,
  benchmark_return_pct: 8.1,
  excess_return_pct: 4.4,
  max_drawdown_pct: 6.2,
  sharpe_ratio: 1.42,
  sortino_ratio: 1.88,
  calmar_ratio: 2.1,
  volatility_pct: 15.4,
  win_rate_pct: 100,
  profit_factor: 2.35,
  trade_count: 1,
  trades: [
    {
      entry_date: "2026-12-21",
      exit_date: "2026-12-23",
      entry_price: 1700,
      exit_price: 1728,
      quantity: 62.3,
      pnl: 12500,
      return_pct: 12.5,
      holding_days: 2,
      exit_reason: "window_end",
    },
  ],
  equity_curve: [
    { date: "2026-12-21", equity: 100000, benchmark: 100000, drawdown_pct: 0 },
    { date: "2026-12-22", equity: 105200, benchmark: 102400, drawdown_pct: 0 },
    { date: "2026-12-23", equity: 112500, benchmark: 108100, drawdown_pct: 2.1 },
  ],
  monthly_returns: { "2026-11": 3.2, "2026-12": 9.1 },
  assumptions: [
    { key: "execution_price", value: "next_open" },
    { key: "corporate_actions", value: "adjusted_or_unadjusted_eod_as_supplied" },
    { key: "future_enum", value: "some_new_enum_value" },
  ],
  warnings: [],
};

const backtestSummary = {
  scope: "overall",
  code: null,
  eval_window_days: 10,
  engine_version: "v1",
  total_evaluations: 12,
  completed_count: 10,
  insufficient_count: 2,
  long_count: 8,
  cash_count: 4,
  win_count: 6,
  loss_count: 3,
  neutral_count: 1,
  direction_accuracy_pct: 66.7,
  win_rate_pct: 60,
  neutral_rate_pct: 10,
  avg_stock_return_pct: 2.45,
  avg_simulated_return_pct: 1.8,
  stop_loss_trigger_rate: 20,
  take_profit_trigger_rate: 30,
};

const backtestResultItem = {
  analysis_history_id: 101,
  analysis_query_id: "q-101",
  analysis_created_at: "2026-12-01T09:30:00",
  code: "600519",
  stock_name: "贵州茅台",
  analysis_date: "2026-12-01",
  eval_window_days: 10,
  engine_version: "v1",
  eval_status: "completed",
  evaluated_at: "2026-12-15T15:00:00",
  operation_advice: "buy",
  position_recommendation: "long",
  start_price: 1600,
  end_close: 1728,
  max_high: 1740,
  min_low: 1580,
  stock_return_pct: 8,
  actual_return_pct: 8,
  actual_movement: "up",
  direction_expected: "up",
  direction_correct: true,
  outcome: "win",
  stop_loss: 1520,
  take_profit: 1760,
  hit_stop_loss: false,
  hit_take_profit: false,
  first_hit: "take_profit",
  first_hit_date: "2026-12-12",
  first_hit_trading_days: 9,
  simulated_entry_price: 1605,
  simulated_exit_price: 1720,
  simulated_exit_reason: "window_end",
  simulated_return_pct: 7.16,
};

function backtestRoutes(overrides: Record<string, unknown> = {}) {
  return {
    [`GET ${API}/api/v1/backtest/strategies`]: { body: { strategies: backtestStrategies } },
    [`GET ${API}/api/v1/stocks/600519/history?period=daily&days=250`]: { body: backtestHistory },
    [`GET ${API}/api/v1/backtest/performance`]: { body: backtestSummary },
    [`GET ${API}/api/v1/backtest/results?page=1&limit=20`]: {
      body: { total: 1, page: 1, limit: 20, items: [backtestResultItem] },
    },
    ...overrides,
  };
}

Object.assign(routes, signalRoutes(), portfolioRoutes(), backtestRoutes(), {
  [`POST ${API}/api/v1/backtest/parameterized`]: { body: parameterizedResult },
  [`GET ${API}/api/v1/agent/chat/sessions/sess-1`]: { body: { session_id: "sess-1", messages: [{ role: "user", content: "茅台的趋势如何？" }, { role: "assistant", content: "当前处于上升通道，注意量能变化。" }], session_state: { selected_skill_ids: ["chan_theory"] } } },
});


routes["POST http://127.0.0.1:8000/api/v1/portfolio/positions/600519/analysis"] = { body: { task_id: "mock-analysis-only", symbol: "600519", status: "pending" } };
