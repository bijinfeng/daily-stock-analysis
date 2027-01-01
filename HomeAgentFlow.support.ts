import { open, type StubRequest, type StubResponse } from "nsh/test";
import { routes } from "./AgentUiFixes.support";
import { SERVER_BASE_KEY } from "./src/server-config";

export const API = "http://127.0.0.1:8000";
export const quote = {
  stock_code: "600519", stock_name: "贵州茅台", current_price: 1728,
  change: -18.5, change_percent: -1.06, open: 1750, high: 1760, low: 1720,
  prev_close: 1746.5, volume: 123456, amount: 213456789, update_time: "2026-12-28 15:00:00",
};
export const history = {
  stock_code: "600519", stock_name: "贵州茅台", period: "daily", price_adjustment: "qfq", ohlc_synthesized: false,
  data: [{ date: "2026-12-25", open: 1740, high: 1750, low: 1720, close: 1728, volume: 123456, amount: 213456789, change_percent: -1.06 }],
};
// Keep a response pending through real user steps, independent of host navigation speed.
// Always release in finally as well, so a failed assertion cannot strand the request.
export function responseGate(response: StubResponse) {
  let release!: () => void;
  const pending = new Promise<StubResponse>(resolve => {
    release = () => resolve(response);
  });
  return { response: pending, release };
}

export function launch(overrides: Record<string, StubResponse | ((request: StubRequest) => StubResponse | Promise<StubResponse>)> = {}, width = 1440) {
  return open("./App.tsx", {
    platform: "macos", width, height: 900,
    storage: { [SERVER_BASE_KEY]: API },
    network: {
      ...routes,
      [`GET ${API}/api/v1/stocks/watchlist`]: { body: { stock_codes: ["600519"] } },
      [`GET ${API}/api/v1/stocks/600519/quote`]: { body: quote },
      [`GET ${API}/api/v1/stocks/600519/history?period=daily&days=30`]: { body: history },
      [`GET ${API}/api/v1/data/overview`]: { body: {} },
      [`GET ${API}/api/v1/data/capabilities`]: { body: {} },
      [`GET ${API}/api/v1/intelligence/sources?page_size=50`]: { body: { items: [], total: 0 } },
      [`GET ${API}/api/v1/intelligence/items?page_size=30`]: { body: { items: [], total: 0 } },
      [`GET ${API}/api/v1/market-sentiment/snapshots?*`]: { body: { items: [] } },
      [`GET ${API}/api/v1/market-sentiment/trend?*`]: { body: { items: [], session_dates: [], missing_dates: [] } },
      [`GET ${API}/api/v1/agent/chat/sessions/sess-1`]: { body: {
        session_id: "sess-1", messages: [{ role: "user", content: "原会话问题" }, { role: "assistant", content: "原会话回答" }],
        session_state: { selected_skill_ids: ["chan_theory"] },
      } },
      ...overrides,
    },
  });
}
