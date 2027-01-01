import { open, type App, type StubResponse, type StubRequest } from "nsh/test";
type LedgerStub = StubResponse | ((request: StubRequest) => StubResponse | Promise<StubResponse>);
import { routes } from "./PortfolioSignalUiFixes.support";
import { SERVER_BASE_KEY } from "./src/server-config";
export const API = "http://127.0.0.1:8000/api/v1/portfolio";
export const cash = { id: 71, account_id: 1, event_date: "2027-01-01", direction: "in", amount: 12.5, currency: "USD", note: "synthetic cash", source_uid: null, created_at: null };
export const action = { id: 81, account_id: 1, effective_date: "2027-01-01", symbol: "AAPL", market: "us", currency: "USD", action_type: "cash_dividend", cash_dividend_per_share: null, split_ratio: null, note: null, created_at: null };
export const ledgerRoutes: Record<string, StubResponse> = {
  ...routes,
  [`GET ${API}/cash-ledger?page=1&page_size=20`]: { body: { items: [cash], total: 1, page: 1, page_size: 20 } },
  [`GET ${API}/corporate-actions?page=1&page_size=20`]: { body: { items: [action], total: 1, page: 1, page_size: 20 } },
  [`GET ${API}/cash-ledger?account_id=1&page=1&page_size=20`]: { body: { items: [cash], total: 1, page: 1, page_size: 20 } },
  [`GET ${API}/corporate-actions?account_id=1&page=1&page_size=20`]: { body: { items: [action], total: 1, page: 1, page_size: 20 } },
  [`POST ${API}/cash-ledger`]: { body: { id: 72 } },
  [`POST ${API}/corporate-actions`]: { body: { id: 82 } },
  [`DELETE ${API}/cash-ledger/71`]: { body: { deleted: 1 } },
  [`DELETE ${API}/corporate-actions/81`]: { body: { deleted: 1 } },
};
export async function launch(overrides: Record<string, LedgerStub> = {}, width = 1280, height = 820, colorScheme: "light" | "dark" = "light") {
  const app = await open("./App.tsx", { platform: "macos", width: Math.max(1280, width), height, colorScheme, clock: {}, storage: { [SERVER_BASE_KEY]: "http://127.0.0.1:8000", "dsa.appearance.v1": colorScheme }, network: { ...ledgerRoutes, ...overrides } });
  await app.press("label:真实持仓");
  await app.waitFor("华泰主账户");
  if (width < 1280) await app.setViewport(width, height);
  return app;
}
export async function ledger(app: App, kind = "现金流水") {
  await app.press("label:账本操作");
  await app.press(`label:查看${kind}`);
  await app.waitFor(`label:${kind}记录`);
}
export async function fill(app: App, kind = "现金流水") {
  await app.press(`label:新增${kind}`);
  await app.press("label:账本账户");
  await app.press("华泰主账户");
  await app.clear("label:账本日期");
  await app.type("label:账本日期", "2027-01-01");
  await app.clear("label:账本币种");
  await app.type("label:账本币种", "usd");
  await app.type("label:账本数值", "12.5");
  if (kind === "公司行动") await app.type("label:行动股票代码", " aapl ");
}
export const writes = (app: App) => app.requests().filter(r => r.method === "POST" || r.method === "DELETE");
