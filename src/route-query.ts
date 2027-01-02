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
