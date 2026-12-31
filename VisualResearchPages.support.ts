import type { StubResponse } from "nsh/test";

export const API = "http://127.0.0.1:8000";
const quote = { stock_code: "600519", stock_name: "贵州茅台", current_price: 1728, change: -18.5, change_percent: -1.06, open: 1750, high: 1760, low: 1720, prev_close: 1746.5, volume: 123456, amount: 213456789, update_time: "2026-12-28 15:00:00" };
const summary = { period: "today", from_date: "2026-12-30", to_date: "2026-12-30", total_calls: 5, total_prompt_tokens: 1200, total_completion_tokens: 800, total_tokens: 2000, by_call_type: [{ call_type: "analysis", calls: 3, prompt_tokens: 800, completion_tokens: 500, total_tokens: 1300 }], by_model: [{ model: "gpt-4o-mini", calls: 5, prompt_tokens: 1200, completion_tokens: 800, total_tokens: 2000, max_total_tokens: 620 }] };
export function researchRoutes(login = false, setup = false): Record<string, StubResponse> {
  const auth = { authEnabled: login, loggedIn: !login, passwordSet: !setup, passwordChangeable: true, setupState: "enabled" };
  return {
    [`GET ${API}/api/v1/auth/status`]: { body: auth },
    [`GET ${API}/api/auth/status`]: { body: auth },
    [`GET ${API}/api/health`]: { body: { status: "ok", version: "0.1.0", uptimeSeconds: 3600 } },
    [`GET ${API}/api/v1/plugins`]: { body: { statuses: [], startup_order: [] } },
    [`GET ${API}/api/v1/history?limit=5`]: { body: { total: 1, page: 1, limit: 5, items: [{ id: 1, query_id: "q-home", stock_code: "600519", stock_name: "贵州茅台", report_type: "detailed", sentiment_score: 75, operation_advice: "买入", analysis_summary: "趋势向好", created_at: "2026-12-30T10:00:00" }] } },
    [`GET ${API}/api/v1/stocks/watchlist`]: { body: { stock_codes: ["600519"], message: "当前自选 1 只股票" } },
    [`GET ${API}/api/v1/stocks/600519/quote`]: { body: quote },
    [`GET ${API}/api/v1/stocks/600519/history?period=daily&days=30`]: { body: { stock_code: "600519", stock_name: "贵州茅台", period: "daily", price_adjustment: "qfq", ohlc_synthesized: false, data: [{ date: "2026-12-25", open: 1740, high: 1750, low: 1720, close: 1728, volume: 123456, amount: 213456789, change_percent: -1.06 }, { date: "2026-12-24", open: 1760, high: 1770, low: 1740, close: 1746.5, volume: 100000, amount: 180000000, change_percent: 0.85 }] } },
    [`GET ${API}/api/v1/alerts/rules?page_size=100`]: { body: { items: [], total: 0, page: 1, page_size: 100 } },
    [`GET ${API}/api/v1/analysis/tasks?limit=20`]: { body: { total: 1, tasks: [{ task_id: "task-1", task_type: "stock_analysis", status: "completed", progress: 100, created_at: "2026-12-30T09:00:00Z" }] } },
    [`GET ${API}/api/v1/usage/summary?period=today`]: { body: summary },
    [`GET ${API}/api/v1/usage/dashboard?period=today&limit=20`]: { body: { ...summary, recent_calls: [{ id: 1, called_at: "2026-12-31T05:22:43Z", call_type: "analysis", model: "gpt-4o-mini", provider: "openai", stock_code: "600519", prompt_tokens: 300, completion_tokens: 180, total_tokens: 480, latency_ms: 420, status: "success", error_code: null }] } },
  };
}
