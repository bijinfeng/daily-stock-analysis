import { expect, test } from "nsh/test";
import { decodeHoldingsQuery, encodeHoldingsQuery, decodeScreenerQuery, encodeScreenerQuery } from "./src/route-query";

// Literal expectations catch dropped supported fields, unsafe accepted values,
// ambiguous key precedence, default pollution, or leaking mutation/private fields.
test("holdings codec supplies defaults and omits them from the address", () => {
  const defaults = decodeHoldingsQuery("/holdings");
  expect(defaults).toEqual({ tab: "positions", account_id: null, cost_method: "fifo", as_of: "", page: 1 });
  expect(encodeHoldingsQuery(defaults)).toBe("");
  expect(encodeHoldingsQuery(decodeHoldingsQuery("/holdings?tab=positions&cost_method=fifo&page=1"))).toBe("");
});

test("holdings codec round trips only the supported applied filters", () => {
  const values = decodeHoldingsQuery("/holdings?tab=trades&account_id=17&cost_method=avg&as_of=2024-02-29&page=3#list");
  expect(values).toEqual({ tab: "trades", account_id: 17, cost_method: "avg", as_of: "2024-02-29", page: 3 });
  expect(encodeHoldingsQuery(values)).toBe("tab=trades&account_id=17&cost_method=avg&as_of=2024-02-29&page=3");
  expect(encodeHoldingsQuery(decodeHoldingsQuery("/holdings?tab=import"))).toBe("tab=import");
});

test("holdings codec rejects invalid enum numeric and calendar values", () => {
  for (const value of ["0", "-1", "1.5", "1e2", "01", "Infinity", "NaN", "9007199254740992", "%201", "1%0A"]) {
    expect(encodeHoldingsQuery(decodeHoldingsQuery(`/holdings?account_id=${value}&page=${value}`))).toBe("");
  }
  for (const asOf of ["2026-02-29", "2024-04-31", "2024-13-01", "2024-1-01", "2024-01-01T00:00:00Z", "2024-01-01%26token%3Dprivate"]) {
    expect(encodeHoldingsQuery(decodeHoldingsQuery(`/holdings?as_of=${asOf}`))).toBe("");
  }
  expect(encodeHoldingsQuery(decodeHoldingsQuery("/holdings?tab=risk&cost_method=lifo"))).toBe("");
  expect(encodeHoldingsQuery(decodeHoldingsQuery("/holdings?account_id=9007199254740991&page=9007199254740991"))).toBe("account_id=9007199254740991&page=9007199254740991");
});

test("holdings encoder validates supplied values rather than trusting callers", () => {
  const defaults = decodeHoldingsQuery("/holdings");
  expect(encodeHoldingsQuery({ ...defaults, tab: "unknown", account_id: -1, cost_method: "lifo", as_of: "2024-02-30", page: Infinity })).toBe("");
  expect(encodeHoldingsQuery({ ...defaults, account_id: 1.5, page: NaN })).toBe("");
});

test("holdings codec discards duplicate keys even when bare or malformed", () => {
  for (const key of ["tab", "account_id", "cost_method", "as_of", "page"]) {
    const valid = { tab: "trades", account_id: "17", cost_method: "avg", as_of: "2024-02-29", page: "3" }[key];
    for (const pair of [`${key}=${valid}&${key}=${valid}`, `${key}&${key}=${valid}`, `${key}=${valid}&${key}`, `${key}=%ZZ&${key}=${valid}`, `${key}=${valid}&${key}=%ZZ`, `${key}=${valid}&${key}=${valid}&${key}=${valid}`]) {
      expect(encodeHoldingsQuery(decodeHoldingsQuery(`/holdings?${pair}`))).toBe("");
    }
  }
  expect(encodeHoldingsQuery(decodeHoldingsQuery("/holdings?account%5Fid=17&account_id=18&page=2"))).toBe("page=2");
});

test("holdings codec never encodes unknown sensitive fields", () => {
  const values = { ...decodeHoldingsQuery("/holdings?account_id=2&token=private&account_name=private&notes=private&quantity=100"), token: "private", account_name: "private", notes: "private", quantity: 100 };
  expect(encodeHoldingsQuery(values)).toBe("account_id=2");
});

test("screener codec supplies defaults and omits explicit defaults", () => {
  const defaults = decodeScreenerQuery("/screener");
  expect(defaults).toEqual({ tab: "strategies", market: "cn", strategy: "", run_id: "", max_results: null, risk_enabled: true, portfolio_enabled: true, hotspot_provider: "", hotspot_top: 10, search: "" });
  expect(encodeScreenerQuery(defaults)).toBe("");
  expect(encodeScreenerQuery(decodeScreenerQuery("/screener?tab=strategies&market=cn&risk_enabled=true&portfolio_enabled=true&hotspot_top=10"))).toBe("");
});

test("screener codec restores safe configuration without leaking unknown fields", () => {
  const values = decodeScreenerQuery("/screener?tab=history&market=us&strategy=quality.v2:us-1&run_id=run_2:3&max_results=50&risk_enabled=false&portfolio_enabled=false&hotspot_provider=local.v1&hotspot_top=20&search=%E4%BB%B7%E5%80%BC+Alpha_1.-&token=private#result");
  expect(values).toEqual({ tab: "history", market: "us", strategy: "quality.v2:us-1", run_id: "run_2:3", max_results: 50, risk_enabled: false, portfolio_enabled: false, hotspot_provider: "local.v1", hotspot_top: 20, search: "价值 Alpha_1.-" });
  expect(encodeScreenerQuery(values)).toBe("tab=history&market=us&strategy=quality.v2%3Aus-1&run_id=run_2%3A3&max_results=50&risk_enabled=false&portfolio_enabled=false&hotspot_provider=local.v1&hotspot_top=20&search=%E4%BB%B7%E5%80%BC%20Alpha_1.-");
  for (const tab of ["check", "run", "history"]) expect(encodeScreenerQuery(decodeScreenerQuery(`/screener?tab=${tab}`))).toBe(`tab=${tab}`);
  const withPrivateFields = { ...values, token: "private", parameters: "private", account_id: 17, saved_view_name: "private" };
  expect(encodeScreenerQuery(withPrivateFields)).toBe("tab=history&market=us&strategy=quality.v2%3Aus-1&run_id=run_2%3A3&max_results=50&risk_enabled=false&portfolio_enabled=false&hotspot_provider=local.v1&hotspot_top=20&search=%E4%BB%B7%E5%80%BC%20Alpha_1.-");
});

test("screener codec bounds integer settings and accepts only explicit booleans", () => {
  for (const value of ["0", "-1", "51", "1.5", "1e1", "01", "9007199254740992", "NaN", "1%0A"]) {
    expect(encodeScreenerQuery(decodeScreenerQuery(`/screener?max_results=${value}&hotspot_top=${value}`))).toBe("");
  }
  expect(encodeScreenerQuery(decodeScreenerQuery("/screener?max_results=1&hotspot_top=1"))).toBe("max_results=1&hotspot_top=1");
  expect(encodeScreenerQuery(decodeScreenerQuery("/screener?max_results=50&hotspot_top=50"))).toBe("max_results=50&hotspot_top=50");
  for (const value of ["0", "1", "False", "FALSE", "yes", "false%0A", "%ZZ", ""]) {
    const result = decodeScreenerQuery(`/screener?risk_enabled=${value}&portfolio_enabled=${value}`);
    expect(result.risk_enabled).toBe(true);
    expect(result.portfolio_enabled).toBe(true);
  }
  expect(encodeScreenerQuery(decodeScreenerQuery("/screener?tab=bogus&market=hk"))).toBe("");
});

test("screener codec rejects identifier separators controls and overlong values", () => {
  for (const value of ["a%26token%3Dprivate", "a%3Fb", "a%23b", "a%2Fb", "a%5Cb", "a%0Ab", "a%00b", "a+b", "%E4%BB%B7%E5%80%BC", "x".repeat(129)]) {
    expect(encodeScreenerQuery(decodeScreenerQuery(`/screener?strategy=${value}&run_id=${value}&hotspot_provider=${value}`))).toBe("");
  }
  expect(encodeScreenerQuery(decodeScreenerQuery(`/screener?hotspot_provider=${"a".repeat(65)}`))).toBe("");
  expect(decodeScreenerQuery(`/screener?strategy=${"a".repeat(128)}&run_id=${"b".repeat(128)}&hotspot_provider=${"c".repeat(64)}`).strategy.length).toBe(128);
  expect(decodeScreenerQuery(`/screener?run_id=${"b".repeat(128)}`).run_id.length).toBe(128);
  expect(decodeScreenerQuery(`/screener?hotspot_provider=${"c".repeat(64)}`).hotspot_provider.length).toBe(64);
});

test("screener search preserves printable text with safe URI encoding and excludes unknown keys", () => {
  const defaults = decodeScreenerQuery("/screener");
  const cases = [
    ["2,000", "search=2%2C000"],
    ["𠀀 value", "search=%F0%A0%80%80%20value"],
    ["P/E (quality) >= 10%", "search=P%2FE%20(quality)%20%3E%3D%2010%25"],
    [" Alpha  value ", "search=%20Alpha%20%20value%20"],
    ["a&token=private?#/\\:b", "search=a%26token%3Dprivate%3F%23%2F%5C%3Ab"],
  ];
  for (const [search, encoded] of cases) {
    const values = { ...defaults, search, token: "excluded" };
    expect(encodeScreenerQuery(values)).toBe(encoded);
    expect(decodeScreenerQuery(`/screener?${encoded}&rows=excluded`).search).toBe(search);
  }
  expect(decodeScreenerQuery(`/screener?search=${"中".repeat(100)}`).search.length).toBe(100);
  expect(encodeScreenerQuery(decodeScreenerQuery("/screener?note=why?&search=Alpha+value#list"))).toBe("search=Alpha%20value");
});

test("screener search rejects controls overlong and ill-formed Unicode values", () => {
  for (const value of ["a%0Ab", "a%00b", "a%09b", "a%7Fb", "a%C2%85b", "%ED%A0%80", "%ZZ", "x".repeat(101)]) {
    expect(encodeScreenerQuery(decodeScreenerQuery(`/screener?search=${value}`))).toBe("");
  }
  const defaults = decodeScreenerQuery("/screener");
  for (const search of ["a\u0000b", "a\u0085b", "\ud800", "\udfff"]) {
    expect(encodeScreenerQuery({ ...defaults, search })).toBe("");
  }
});

test("screener codec discards all ambiguous duplicate values", () => {
  const entries = { tab: "run", market: "us", strategy: "quality", run_id: "run-1", max_results: "5", risk_enabled: "false", portfolio_enabled: "false", hotspot_provider: "local", hotspot_top: "2", search: "value" };
  for (const [key, value] of Object.entries(entries)) {
    for (const pair of [`${key}=${value}&${key}=${value}`, `${key}&${key}=${value}`, `${key}=${value}&${key}`, `${key}=%ZZ&${key}=${value}`, `${key}=${value}&${key}=%ZZ`]) {
      expect(encodeScreenerQuery(decodeScreenerQuery(`/screener?${pair}`))).toBe("");
    }
  }
  expect(encodeScreenerQuery(decodeScreenerQuery("/screener?%ZZ=bad&strategy=quality&search=value"))).toBe("strategy=quality&search=value");
});

test("screener encoder validates untrusted caller values too", () => {
  const defaults = decodeScreenerQuery("/screener");
  expect(encodeScreenerQuery({ ...defaults, tab: "bad", market: "hk", strategy: "bad&token=private", run_id: "x".repeat(129), max_results: Infinity, hotspot_top: 0, hotspot_provider: "local/private", search: "bad\u0000fragment" })).toBe("");
  expect(encodeScreenerQuery({ ...defaults, max_results: NaN, hotspot_top: 1.5 })).toBe("");
});
