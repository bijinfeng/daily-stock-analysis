import { open, type StubRequest, type StubResponse } from "nsh/test";
import { launchOptions } from "./ResearchUiFixes.support";
import type { MarketFreshness, StockHistory, StockQuote } from "./src/api";
export { API } from "./VisualResearchPages.support";

export const fresh: MarketFreshness = { source: "tencent", fetched_at: 1798624800, age_seconds: 12, stale: false, max_age_seconds: 60, cache: "none" };
export const old: MarketFreshness = { source: "legacy-feed", fetched_at: 1798624800, age_seconds: 90000, stale: true, max_age_seconds: 86400, cache: "sqlite" };
export const quote: StockQuote = { stock_code: "600519", stock_name: "贵州茅台", current_price: 1728, change: -18.5, change_percent: -1.06, open: 1750, high: 1760, low: 1720, prev_close: 1746.5, volume: 123456, amount: 213456789, update_time: "2026-12-30 15:00:00", freshness: fresh };
export const history: StockHistory = { stock_code: "600519", stock_name: "贵州茅台", period: "daily", price_adjustment: "qfq", ohlc_synthesized: false, freshness: old, data: [
  { date: "2026-12-25", open: 1740, high: 1750, low: 1720, close: 1728, volume: 123456, amount: 213456789, change_percent: -1.06 },
  { date: "2026-12-24", open: 1760, high: 1770, low: 1740, close: 1746.5, volume: 100000, amount: 180000000, change_percent: 0.85 },
] };
export type Routes = Record<string, StubResponse | ((request: StubRequest) => StubResponse | Promise<StubResponse>)>;
export async function launch(overrides: Routes = {}, scheme: "light" | "dark" = "light") {
  const options = launchOptions(scheme);
  const app = await open("./App.tsx", { ...options, network: {
    ...(options.network as Routes),
    "GET http://127.0.0.1:8000/api/v1/stocks/600519/quote": { body: quote },
    "GET http://127.0.0.1:8000/api/v1/stocks/600519/history?period=daily&days=30": { body: history },
    ...overrides,
  } });
  await app.waitFor("role:tab[分析任务]");
  return app;
}
export function responseGate(response: StubResponse) {
  let release!: () => void;
  const pending = new Promise<StubResponse>(resolve => { release = () => resolve(response); });
  return { response: pending, release };
}
