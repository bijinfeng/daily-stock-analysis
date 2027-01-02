import { open, type App, type OpenOptions, type StubRequest, type StubResponse } from "nsh/test";
import { ledgerRoutes, API as PORTFOLIO } from "./PortfolioLedgerActions.support";
import { SERVER_BASE_KEY } from "./src/server-config";
export { snapshot } from "./SignalsBacktestUrl.support";
export const API = PORTFOLIO;
type Stub = StubResponse | ((request: StubRequest) => StubResponse | Promise<StubResponse>);
export const snapshotBody = ledgerRoutes[`GET ${API}/snapshot?cost_method=fifo`]!.body as Record<string, unknown>;
const riskBody = ledgerRoutes[`GET ${API}/risk?cost_method=fifo`]!.body as Record<string, unknown>;
const tradesBody = ledgerRoutes[`GET ${API}/trades?page=1&page_size=20`]!.body as Record<string, unknown>;
// Match the server's OFFSET semantics: an out-of-range page is empty, not clamped.
export function tradePage(request: StubRequest, total = 60) {
  const params = new URL(request.url).searchParams;
  const page = Number(params.get("page") ?? 1);
  const pageSize = Number(params.get("page_size") ?? 20);
  const template = (tradesBody.items as Record<string, unknown>[])[0]!;
  const all = Array.from({ length: total }, (_, index) => ({ ...template, id: index + 1, account_id: Number(params.get("account_id") ?? template.account_id) }));
  return { body: { ...tradesBody, items: all.slice((page - 1) * pageSize, page * pageSize), total, page, page_size: pageSize } };
}
function scoped(body: Record<string, unknown>, request: StubRequest) {
  const params = new URL(request.url).searchParams;
  return { body: { ...body, as_of: params.get("as_of") ?? "2027-01-02", cost_method: params.get("cost_method") ?? "fifo" } };
}
export async function launch(path = "/console/portfolio", options: OpenOptions = {}, login = false, overrides: Record<string, Stub> = {}) {
  let loggedIn = !login;
  const auth = () => ({ body: { authEnabled: login, loggedIn, passwordSet: true } });
  return open("./LegacyRoutesHarness.tsx", {
    platform: "macos", width: 1280, height: 820, locale: "zh-CN", ...options,
    host: { params: { url: `https://app.invalid${path}`, deploymentBase: "/console/" } },
    storage: { [SERVER_BASE_KEY]: "http://127.0.0.1:8000", "dsa.language.v1": "zh-CN", ...options.storage },
    network: { ...overrides, ...Object.fromEntries(Object.entries({
      ...ledgerRoutes,
      [`GET http://127.0.0.1:8000/api/v1/auth/status`]: auth,
      [`GET http://127.0.0.1:8000/api/auth/status`]: auth,
      [`POST http://127.0.0.1:8000/api/auth/login`]: () => { loggedIn = true; return { body: { ok: true, authEnabled: true } }; },
      [`GET ${API}/snapshot?*`]: request => scoped(snapshotBody, request),
      [`GET ${API}/risk?*`]: request => scoped(riskBody, request),
      [`GET ${API}/trades?*`]: request => tradePage(request),
      [`GET ${API}/trades?page=1&page_size=20`]: request => tradePage(request),
      [`GET ${API}/cash-ledger?*`]: ledgerRoutes[`GET ${API}/cash-ledger?page=1&page_size=20`]!,
      [`GET ${API}/corporate-actions?*`]: ledgerRoutes[`GET ${API}/corporate-actions?page=1&page_size=20`]!,
      [`DELETE ${API}/accounts/1`]: { body: { deleted: 1 } },
    } satisfies Record<string, Stub>).filter(([key]) => !Object.hasOwn(overrides, key))) },
  });
}
export const reads = (app: App, endpoint: string) => app.requests().filter(r => r.method === "GET" && r.url.includes(`${API}/${endpoint}?`));
export const latest = (app: App, endpoint: string) => { const requests = reads(app, endpoint); return requests[requests.length - 1]?.url ?? ""; };
export const writes = (app: App) => app.requests().filter(r => ["POST", "PUT", "PATCH", "DELETE"].includes(r.method) && r.url.includes(API));
export function ring(app: App, selector: string) { return app.viewStyle(selector)?.boxShadow?.some(layer => layer.spread > 0) ?? false; }
export async function tabTo(app: App, selector: string) {
  for (let i = 0; i < 70 && !ring(app, selector); i += 1) await app.keyboard.press("tab");
  if (!ring(app, selector)) throw new Error(`Keyboard did not reach ${selector}`);
}
export function contained(frame: { x: number; width: number } | null, width = 375) { return !!frame && frame.width > 0 && frame.x >= 0 && frame.x + frame.width <= width + 1; }
