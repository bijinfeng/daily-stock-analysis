import { expect, test, open, type StubResponse } from "nsh/test";
import { routes, portfolioRisk } from "./PortfolioSignalUiFixes.support";
import { SERVER_BASE_KEY } from "./src/server-config";
import type { AccountSnapshot, PortfolioSnapshot, PortfolioPosition } from "./src/api";

const API = "http://127.0.0.1:8000";
const missingFx = {
  from_currency: "USD", to_currency: "CNY", rate: null, date: null, source: null,
  updated_at: null, stale: true, inverse: false, quoted_from_currency: null,
  quoted_to_currency: null, quoted_rate: null,
};
const cashAccount: AccountSnapshot = {
  account_id: 1, account_name: "FX 测试账户", owner_id: null, broker: null,
  market: "us", base_currency: "CNY", as_of: "2027-01-01", cost_method: "fifo",
  total_cash: null, total_market_value: 0, total_equity: null, realized_pnl: 0,
  unrealized_pnl: 0, fee_total: 0, tax_total: 0, fx_stale: true, positions: [],
  fx_rates: [missingFx], data_quality: "incomplete",
};
const cashSnapshot: PortfolioSnapshot = {
  as_of: "2027-01-01", cost_method: "fifo", currency: "CNY", account_count: 1,
  total_cash: null, total_market_value: 0, total_equity: null, realized_pnl: 0,
  unrealized_pnl: 0, fee_total: 0, tax_total: 0, fx_stale: true,
  data_quality: "incomplete", limitations: [], accounts: [cashAccount],
};
const position: PortfolioPosition = {
  symbol: "AAPL", market: "us", currency: "USD", quantity: 1, avg_cost: 100,
  total_cost: 100, last_price: 120, market_value_base: null, unrealized_pnl_base: null,
  unrealized_pnl_pct: 20, valuation_currency: "CNY", price_source: "live",
  price_provider: "test", price_timestamp: "2027-01-01T12:00:00Z",
  price_date: "2027-01-01", price_stale: false, price_available: true,
};

async function launch(snapshot: PortfolioSnapshot, overrides: Record<string, StubResponse> = {}) {
  const app = await open("./App.tsx", {
    platform: "macos", width: 1440, height: 1000, clock: {},
    storage: { [SERVER_BASE_KEY]: API },
    network: {
      ...routes,
      [`GET ${API}/api/v1/portfolio/snapshot?cost_method=fifo`]: { body: snapshot },
      [`GET ${API}/api/v1/portfolio/risk?cost_method=fifo`]: { body: portfolioRisk },
      ...overrides,
    },
  });
  await app.press("label:真实持仓");
  await app.waitFor("label:总权益金额");
  return app;
}

test("cash-only missing FX keeps overview and account equity unknown, with incomplete quality", async () => {
  const app = await launch(cashSnapshot);
  expect(app.texts("label:总权益金额")).toEqual(["—"]);
  const text = app.texts().join(" ");
  expect(text).toContain("估值数据不完整");
  expect(text).toContain("总权益 — 现金 — 市值 0.00");
});

test("live price without FX does not imply a known valuation or account P&L", async () => {
  const account = { ...cashAccount, total_cash: 0, total_market_value: null,
    total_equity: null, unrealized_pnl: null, positions: [position] };
  const app = await launch({ ...cashSnapshot, total_cash: 0, total_market_value: null,
    unrealized_pnl: null, accounts: [account] });
  expect(app.texts("label:总权益金额")).toEqual(["—"]);
  const table = app.texts("label:持仓明细").join(" ");
  expect(table).toContain("120.00");
  expect(table).toContain("估值不完整");
  expect(table).toContain("—");
  expect(table).not.toContain("已估值");
  const text = app.texts().join(" ");
  expect(text).toContain("总市值 —");
  expect(text).toContain("浮动盈亏 — 已实现 0.00");
  expect(text).toContain("总权益 — 现金 0.00 市值 —");
  expect(text).toContain("已实现 0.00 浮盈 —");
});

test("CNY 100 plus USD 200 preserves MIXED unknown aggregates, not 300", async () => {
  const cny = { ...cashAccount, total_cash: 100, total_equity: 100,
    fx_stale: false, fx_rates: [], data_quality: "ok" };
  const usd = { ...cny, account_id: 2, account_name: "USD 测试账户",
    base_currency: "USD", total_cash: 200, total_equity: 200 };
  const app = await launch({ ...cashSnapshot, currency: "MIXED", account_count: 2,
    total_market_value: null, realized_pnl: null, unrealized_pnl: null,
    fee_total: null, tax_total: null, fx_stale: false, accounts: [cny, usd] });
  expect(app.texts("label:总权益币种")).toEqual(["MIXED"]);
  expect(app.texts("label:总权益金额")).toEqual(["—"]);
  const text = app.texts().join(" ");
  expect(text).not.toContain("300.00");
  expect(text).toContain("总市值 —");
  expect(text).toContain("浮动盈亏 — 已实现 —");
  expect(text).toContain("估值数据不完整");
  expect(text).toContain("总权益 100.00 现金 100.00");
  expect(text).toContain("总权益 200.00 现金 200.00");
});

for (const fixture of [
  { status: "updated_stale", label: "已更新但过期", stale_count: 1, error_count: 0,
    updated_count: 1, error: null },
  { status: "unsupported", label: "不支持", stale_count: 1, error_count: 0,
    updated_count: 0, error: null },
  { status: "failed", label: "失败", stale_count: 1, error_count: 1,
    updated_count: 0, error: "FX provider unavailable" },
]) {
  test(`FX refresh ${fixture.status} reports pair outcome instead of generic success`, async () => {
    const app = await launch(cashSnapshot, {
      [`POST ${API}/api/v1/portfolio/fx/refresh`]: { body: {
        as_of: "2027-01-01", account_count: 1, refresh_enabled: true,
        disabled_reason: null, pair_count: 1, updated_count: fixture.updated_count,
        stale_count: fixture.stale_count, error_count: fixture.error_count,
        pairs: [{ from_currency: "USD", to_currency: "CNY", status: fixture.status,
          error: fixture.error, rate: fixture.status === "updated_stale" ? {
            from_currency: "USD", to_currency: "CNY", rate: 7,
            rate_date: "2026-12-31", source: "test", updated_at: "2027-01-01T12:00:00Z",
          } : null }],
      } },
    });
    await app.press("label:刷新汇率");
    await app.waitFor("汇率截至 2027-01-01 · 币种对 1 · 更新 " + fixture.updated_count + " · 过期 1 · 失败 " + fixture.error_count);
    const text = app.texts().join(" ");
    expect(text).toContain(`USD/CNY：${fixture.label}`);
    expect(text).not.toContain("汇率刷新完成");
    if (fixture.error) expect(text).toContain(fixture.error);
  });
}
