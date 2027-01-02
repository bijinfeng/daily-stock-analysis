/** Only existing read-only page filters belong in a shareable address.
 * Unknown fields (including mutation drafts) are never emitted.
 * Duplicate keys or aliases are ambiguous and ignored, never picked by order. */
function fields(address: string, aliases: Record<string, string> = {}): Record<string, string> {
  const beforeHash = address.split("#", 1)[0];
  const queryAt = beforeHash.indexOf("?");
  const query = queryAt < 0 ? "" : beforeHash.slice(queryAt + 1);
  const values: Record<string, string> = Object.create(null);
  const seen = new Set<string>();
  for (const entry of query.split("&")) {
    const at = entry.indexOf("=");
    try {
      const rawKey = decodeURIComponent((at < 0 ? entry : entry.slice(0, at)).replace(/\+/g, " "));
      const key = Object.hasOwn(aliases, rawKey) ? aliases[rawKey] : rawKey;
      if (seen.has(key)) { delete values[key]; continue; }
      seen.add(key);
      values[key] = at < 0 ? "" : decodeURIComponent(entry.slice(at + 1).replace(/\+/g, " "));
    } catch { /* A malformed entry must not hide another valid filter. */ }
  }
  return values;
}
function choice(value: string | undefined, choices: readonly string[]): string {
  return value && choices.includes(value) ? value : "";
}
export function filterCode(value: string | undefined): string {
  const code = value?.trim().toUpperCase() ?? "";
  return /^[A-Z0-9][A-Z0-9._-]{0,31}$/.test(code) ? code : "";
}
export function validFilterDate(value: string): boolean {
  if (!/^\d{4}-\d{2}-\d{2}$/.test(value)) return false;
  const date = new Date(`${value}T00:00:00Z`);
  return Number.isFinite(date.getTime()) && date.toISOString().slice(0, 10) === value;
}
function encode(values: Record<string, string>): string {
  return Object.entries(values).filter(([, value]) => value !== "")
    .map(([key, value]) => `${key}=${encodeURIComponent(value)}`).join("&");
}
export interface SignalsQuery {
  market: string;
  action: string;
  status: string;
  source_type: string;
  stock_code: string;
  source_report_id: string;
  market_phase: string;
}
function reportId(value: string | undefined): string {
  return value && /^[1-9]\d*$/.test(value) && Number.isSafeInteger(Number(value)) ? value : "";
}
function signals(values: Partial<SignalsQuery>): SignalsQuery {
  return {
    market: choice(values.market, ["cn", "hk", "us", "jp", "kr", "tw", "au"]),
    action: choice(values.action, ["buy", "add", "hold", "reduce", "sell", "watch", "avoid", "alert"]),
    status: choice(values.status, ["active", "expired", "invalidated", "closed", "archived"]),
    source_type: choice(values.source_type, ["analysis", "agent", "alert", "market_review", "manual"]),
    stock_code: filterCode(values.stock_code),
    source_report_id: reportId(values.source_report_id),
    market_phase: choice(values.market_phase, ["premarket", "intraday", "lunch_break", "closing_auction", "postmarket", "non_trading", "unknown"]),
  };
}
export function decodeSignalsQuery(address: string): SignalsQuery { return signals(fields(address, { sourceReportId: "source_report_id" })); }
export function encodeSignalsQuery(values: SignalsQuery): string { return encode({ ...signals(values) }); }

export interface BacktestQuery {
  tab: string;
  code: string;
  window: number | null;
  from: string;
  to: string;
}
function backtest(values: { tab?: string; code?: string; window?: string; from?: string; to?: string }): BacktestQuery {
  let from = validFilterDate(values.from ?? "") ? values.from! : "";
  let to = validFilterDate(values.to ?? "") ? values.to! : "";
  if (from && to && from > to) { from = ""; to = ""; }
  const window = choice(values.window, ["5", "10", "20", "30"]);
  return { tab: values.tab === "evaluation" ? "evaluation" : "parameterized", code: filterCode(values.code), window: window ? Number(window) : null, from, to };
}
export function decodeBacktestQuery(address: string): BacktestQuery { return backtest(fields(address)); }
export function encodeBacktestQuery(values: BacktestQuery): string {
  const clean = backtest({ ...values, window: values.window === null ? "" : String(values.window) });
  return encode({ tab: clean.tab === "evaluation" ? "evaluation" : "", code: clean.code, window: clean.window === null ? "" : String(clean.window), from: clean.from, to: clean.to });
}

export interface HoldingsQuery {
  tab: string;
  account_id: number | null;
  cost_method: string;
  as_of: string;
  page: number;
}

function positiveInteger(value: string | undefined, max = Number.MAX_SAFE_INTEGER): number | null {
  if (!value) return null;
  const number = Number(value);
  return Number.isSafeInteger(number) && number > 0 && number <= max && String(number) === value ? number : null;
}
function holdings(values: Record<string, string>): HoldingsQuery {
  return {
    tab: choice(values.tab, ["positions", "trades", "import"]) || "positions",
    account_id: positiveInteger(values.account_id),
    cost_method: choice(values.cost_method, ["fifo", "avg"]) || "fifo",
    as_of: validFilterDate(values.as_of ?? "") ? values.as_of : "",
    page: positiveInteger(values.page) ?? 1,
  };
}
export function decodeHoldingsQuery(address: string): HoldingsQuery { return holdings(fields(address)); }
export function encodeHoldingsQuery(values: HoldingsQuery): string {
  const clean = holdings({ tab: values.tab, account_id: String(values.account_id ?? ""), cost_method: values.cost_method, as_of: values.as_of, page: String(values.page) });
  return encode({
    tab: clean.tab === "positions" ? "" : clean.tab,
    account_id: clean.account_id === null ? "" : String(clean.account_id),
    cost_method: clean.cost_method === "fifo" ? "" : clean.cost_method,
    as_of: clean.as_of,
    page: clean.page === 1 ? "" : String(clean.page),
  });
}

export interface ScreenerQuery {
  tab: string;
  market: string;
  strategy: string;
  run_id: string;
  max_results: number | null;
  risk_enabled: boolean;
  portfolio_enabled: boolean;
  hotspot_provider: string;
  hotspot_top: number;
  search: string;
}
function safeIdentifier(value: string | undefined, max: number): string {
  return value && value.length <= max && !/[^A-Za-z0-9._:-]/.test(value) ? value : "";
}
function screenerSearch(value: string | undefined): string {
  const search = value ?? "";
  // Search is text, not an identifier. Keep spaces and punctuation intact;
  // URI encoding contains delimiters. Reject controls and unpaired UTF-16
  // surrogates explicitly (the Unicode flag leaves valid pairs intact).
  return search.length <= 100 && !/[\p{Cc}\uD800-\uDFFF]/u.test(search) ? search : "";
}
function screener(values: Record<string, string>): ScreenerQuery {
  return {
    tab: choice(values.tab, ["strategies", "check", "run", "history"]) || "strategies",
    market: choice(values.market, ["cn", "us"]) || "cn",
    strategy: safeIdentifier(values.strategy, 128),
    run_id: safeIdentifier(values.run_id, 128),
    max_results: positiveInteger(values.max_results, 50),
    risk_enabled: values.risk_enabled !== "false",
    portfolio_enabled: values.portfolio_enabled !== "false",
    hotspot_provider: safeIdentifier(values.hotspot_provider, 64),
    hotspot_top: positiveInteger(values.hotspot_top, 50) ?? 10,
    search: screenerSearch(values.search),
  };
}
export function decodeScreenerQuery(address: string): ScreenerQuery { return screener(fields(address)); }
export function encodeScreenerQuery(values: ScreenerQuery): string {
  const clean = screener({
    tab: values.tab, market: values.market, strategy: values.strategy, run_id: values.run_id,
    max_results: String(values.max_results ?? ""),
    risk_enabled: values.risk_enabled === false ? "false" : "true",
    portfolio_enabled: values.portfolio_enabled === false ? "false" : "true",
    hotspot_provider: values.hotspot_provider, hotspot_top: String(values.hotspot_top), search: values.search,
  });
  return encode({
    tab: clean.tab === "strategies" ? "" : clean.tab,
    market: clean.market === "cn" ? "" : clean.market,
    strategy: clean.strategy, run_id: clean.run_id,
    max_results: clean.max_results === null ? "" : String(clean.max_results),
    risk_enabled: clean.risk_enabled ? "" : "false",
    portfolio_enabled: clean.portfolio_enabled ? "" : "false",
    hotspot_provider: clean.hotspot_provider,
    hotspot_top: clean.hotspot_top === 10 ? "" : String(clean.hotspot_top), search: clean.search,
  });
}
