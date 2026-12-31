import type { StubResponse } from "nsh/test";
const API = "http://127.0.0.1:8000";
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
