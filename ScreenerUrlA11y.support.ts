import { open, type App, type OpenOptions } from "nsh/test";
import { routes } from "./PortfolioSignalUiFixes.support";
import { screeningRoutes, screeningResult, screeningRun } from "./VisualResearchPages.fixtures";
import { SERVER_BASE_KEY } from "./src/server-config";
export const API = "http://127.0.0.1:8000";
const baseStrategy = (screeningRoutes()[`GET ${API}/api/v1/screening/strategies`].body as { strategies: Record<string, unknown>[] }).strategies[0];
// Distinct persisted B catches a cached A being displayed under B's URL.
export const storedRunB = {
  ...screeningRun, run_id: "run-2", strategy: "us_momentum_quality", market: "us",
  result: {
    ...screeningResult, run_id: "run-2", strategy: "us_momentum_quality", market: "us",
    picks: [{ ...screeningResult.picks[0], code: "US002", name: "Stored US Quality" }],
  },
};
export const savedView = { id: "view-1", name: "本地私有名称", strategy: "us_momentum_quality", market: "us", params: { max_results: 7, risk_enabled: false, portfolio_diversity_enabled: false } };
type LocalOptions = Omit<OpenOptions, "network"> & { network?: Exclude<OpenOptions["network"], "live"> };
export async function launch(path: string, options: LocalOptions = {}, login = false) {
  let loggedIn = !login;
  const authStatus = () => ({ body: { authEnabled: login, loggedIn, passwordSet: true } });
  return open("./LegacyRoutesHarness.tsx", {
    platform: "macos", width: 1280, height: 820, locale: "zh-CN", ...options,
    host: { params: { url: `https://app.invalid${path}`, deploymentBase: "/console/" } },
    storage: { [SERVER_BASE_KEY]: API, "dsa.language.v1": "zh-CN", ...options.storage },
    network: {
      ...routes, ...screeningRoutes(),
      [`GET ${API}/api/v1/auth/status`]: authStatus,
      [`GET ${API}/api/auth/status`]: authStatus,
      [`POST ${API}/api/auth/login`]: () => { loggedIn = true; return { body: { ok: true, authEnabled: true } }; },
      [`GET ${API}/api/v1/screening/strategies`]: { body: { strategies: [baseStrategy, { ...baseStrategy, name: "us_momentum_quality", display_name: "美股动量", description: "市值至少 20 亿美元，估算成交额至少 2,000 万美元。综合六项因子评分，每个行业最多入选两只。", market_scope: ["us"] }] } },
      [`GET ${API}/api/v1/screening/views`]: { body: { views: [savedView] } },
      [`GET ${API}/api/v1/screening/history/run-1`]: { body: screeningRun },
      [`GET ${API}/api/v1/screening/status`]: { body: { enabled: true, available: true, engine: "builtin", strategy_count: 2, supported_markets: ["cn", "us"] } },
      [`GET ${API}/api/v1/screening/hotspots?*`]: { body: { enabled: true, hotspots: [] } },
      [`POST ${API}/api/v1/screening/screen`]: { body: screeningResult },
      [`POST ${API}/api/v1/screening/screen/check`]: { body: { strategy: "dual_low", strategy_version: "1.2", market: "cn", passed: true, checks: [{ filter: "pe_ttm_max", field: "pe_ttm", threshold: 15, current_value: 8, status: "pass", passed: true }] } },
      ...options.network,
    },
  });
}
export async function snapshot(app: App, id = "state") {
  await app.host.send("snapshot", { id });
  await app.waitUntil(() => Boolean(app.storage()[`legacy.routes.${id}`]));
  return JSON.parse(app.storage()[`legacy.routes.${id}`]!);
}
export function posts(app: App) { return app.requests().filter(r => r.method === "POST" && r.url.includes("/screening/")); }
export function hotspots(app: App) { return app.requests().filter(r => r.url.includes("/screening/hotspots?")); }
export function ring(app: App, selector: string) { return app.viewStyle(selector)?.boxShadow?.some(layer => layer.spread > 0) ?? false; }
export async function tabTo(app: App, selector: string) {
  for (let i = 0; i < 80 && !ring(app, selector); i += 1) await app.keyboard.press("tab");
  if (!ring(app, selector)) throw new Error(`Keyboard did not reach ${selector}`);
}
export function fits(frame: { x: number; width: number } | null, width: number) { return !!frame && frame.width > 0 && frame.x >= -1 && frame.x + frame.width <= width + 1; }
export async function engine(app: App) { await app.press("选股引擎状态与市场热点"); await app.waitFor("label:热点来源"); }
