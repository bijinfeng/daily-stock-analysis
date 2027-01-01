import { resolveServerBase, serverAddressLabel } from "./server-config";

export interface ApiErrorBody {
  error?: string;
  message?: string;
}

export class ApiError extends Error {
  status: number;
  code: string;

  constructor(status: number, code: string, message: string) {
    super(message);
    this.name = "ApiError";
    this.status = status;
    this.code = code;
  }
}

/** Acquisition freshness, not the trade date or the provider's quote as-of time.
 * Unknown legacy/imported fetch times are null and always stale. */
export interface MarketFreshness {
  source: string;
  fetched_at: number | null; // Unix seconds
  age_seconds: number | null;
  stale: boolean;
  max_age_seconds: number;
  cache: "none" | "memory" | "sqlite";
}

export interface StockQuote {
  stock_code: string;
  stock_name: string;
  current_price: number;
  change: number;
  change_percent: number;
  open: number | null;
  high: number | null;
  low: number | null;
  prev_close: number;
  volume: number;
  amount: number | null;
  update_time: string;
  freshness?: MarketFreshness;
}

export interface KLineBar {
  date: string;
  open: number;
  high: number;
  low: number;
  close: number;
  volume: number;
  amount: number | null;
  change_percent: number | null;
}

export interface StockHistory {
  stock_code: string;
  stock_name: string | null;
  period: string;
  data: KLineBar[];
  price_adjustment: string;
  ohlc_synthesized: boolean;
  freshness?: MarketFreshness;
}

export interface MarketSnapshot {
  quote: StockQuote;
  history: StockHistory;
}

export function configuredBase(): string {
  return resolveServerBase().base;
}

export function apiBase(): string {
  return configuredBase();
}

async function parseError(response: Response): Promise<ApiError> {
  let body: ApiErrorBody = {};
  try {
    body = (await response.json()) as ApiErrorBody;
  } catch {
    body = {};
  }
  const code = body.error || `http_${response.status}`;
  const message =
    body.message ||
    (response.status === 503
      ? "行情服务暂时不可用，请确认服务端已启动并配置了可用数据源。"
      : `请求失败（HTTP ${response.status}）`);
  return new ApiError(response.status, code, message);
}

export type HttpMethod = "GET" | "POST" | "PATCH" | "PUT" | "DELETE";

export interface RequestOptions {
  method?: HttpMethod;
  body?: unknown;
  signal?: AbortSignal;
}

export async function request<T>(
  path: string,
  options: RequestOptions | AbortSignal = {},
): Promise<T> {
  const opts: RequestOptions =
    options instanceof AbortSignal ? { signal: options } : (options as RequestOptions);
  const method = opts.method ?? "GET";
  const headers: Record<string, string> = { Accept: "application/json" };
  let body: string | undefined;
  if (opts.body !== undefined) {
    headers["Content-Type"] = "application/json";
    body = JSON.stringify(opts.body);
  }
  const response = await fetch(`${apiBase()}${path}`, {
    method,
    headers,
    body,
    signal: opts.signal,
    credentials: "include",
  });
  if (!response.ok) {
    throw await parseError(response);
  }
  if (response.status === 204) {
    return undefined as T;
  }
  return (await response.json()) as T;
}

export const getJson = <T>(path: string, signal?: AbortSignal): Promise<T> =>
  request<T>(path, signal ? { signal } : {});

export const postJson = <T>(path: string, body?: unknown): Promise<T> =>
  request<T>(path, { method: "POST", body });

export const patchJson = <T>(path: string, body?: unknown): Promise<T> =>
  request<T>(path, { method: "PATCH", body });

export const putJson = <T>(path: string, body?: unknown): Promise<T> =>
  request<T>(path, { method: "PUT", body });

export const deleteJson = <T>(path: string): Promise<T> =>
  request<T>(path, { method: "DELETE" });

export function fetchQuote(code: string, signal?: AbortSignal): Promise<StockQuote> {
  return request<StockQuote>(
    `/api/v1/stocks/${encodeURIComponent(code.trim())}/quote`,
    signal,
  );
}

export function fetchHistory(
  code: string,
  days: number,
  signal?: AbortSignal,
): Promise<StockHistory> {
  return request<StockHistory>(
    `/api/v1/stocks/${encodeURIComponent(code.trim())}/history?period=daily&days=${days}`,
    signal,
  );
}

export async function fetchMarketSnapshot(
  code: string,
  days: number,
  signal?: AbortSignal,
): Promise<MarketSnapshot> {
  const [quote, history] = await Promise.all([
    fetchQuote(code, signal),
    fetchHistory(code, days, signal),
  ]);
  return { quote, history };
}

// ---------------------------------------------------------------------------
// 通用分页
// ---------------------------------------------------------------------------

export interface Page<T> {
  items: T[];
  total: number;
  page: number;
  page_size: number;
}

function query(params: Record<string, string | number | boolean | undefined | null>): string {
  const parts: string[] = [];
  for (const key of Object.keys(params)) {
    const value = params[key];
    if (value === undefined || value === null || value === "") continue;
    parts.push(`${encodeURIComponent(key)}=${encodeURIComponent(String(value))}`);
  }
  return parts.length ? `?${parts.join("&")}` : "";
}

// ---------------------------------------------------------------------------
// 认证 / 宿主
// ---------------------------------------------------------------------------

export interface AuthStatus {
  authEnabled: boolean;
  loggedIn: boolean;
  passwordSet: boolean;
  passwordChangeable: boolean;
  setupState: string;
}

export function fetchAuthStatus(signal?: AbortSignal): Promise<AuthStatus> {
  return getJson<AuthStatus>("/api/v1/auth/status", signal);
}

export function login(password: string): Promise<{ ok: boolean; authEnabled: boolean }> {
  return postJson("/api/auth/login", { password });
}

export function logout(): Promise<{ ok: boolean }> {
  return postJson("/api/v1/auth/logout");
}

export interface AuthSettingsInput {
  authEnabled?: boolean;
  password?: string;
  passwordConfirm?: string;
  currentPassword?: string;
}

/** Enables/disables auth and sets the initial admin password. */
export function updateAuthSettings(input: AuthSettingsInput): Promise<AuthStatus> {
  return postJson<AuthStatus>("/api/v1/auth/settings", input);
}

export interface ChangePasswordInput {
  currentPassword: string;
  newPassword: string;
  newPasswordConfirm: string;
}

export function changePassword(input: ChangePasswordInput): Promise<void> {
  return postJson<void>("/api/v1/auth/change-password", input);
}

export interface PluginStatus {
  id: string;
  name: string;
  version: string;
  state: "registered" | "disabled" | "initialized" | "running" | "stopped" | "failed" | { failed: string };
  enabled: boolean;
  capabilities: string[];
  requires: string[];
  provides: string[];
  providers?: string[];
}

export interface HostReport {
  statuses: PluginStatus[];
  startup_order: string[];
}

export function fetchPlugins(signal?: AbortSignal): Promise<HostReport> {
  return getJson<HostReport>("/api/v1/plugins", signal);
}

export interface Health {
  status: string;
  timestamp: string;
  version: string;
  uptime_seconds?: number;
  uptimeSeconds?: number;
}

export function fetchHealth(signal?: AbortSignal): Promise<Health> {
  return getJson<Health>("/api/health", signal);
}

// ---------------------------------------------------------------------------
// 首页概览（自选 / 创建分析）
// ---------------------------------------------------------------------------

export interface WatchlistResponse {
  stock_codes: string[];
  message?: string;
}

export function fetchWatchlist(signal?: AbortSignal): Promise<WatchlistResponse> {
  return getJson<WatchlistResponse>("/api/v1/stocks/watchlist", signal);
}

export interface AnalyzeResponse {
  status?: string;
  message?: string;
  record_id?: number | null;
  query_id?: string | null;
  task_id?: string | null;
  summary?: {
    operation_advice?: string | null;
    action?: string | null;
    sentiment_score?: number | null;
    analysis_summary?: string | null;
  } | null;
  meta?: { stock_code?: string; stock_name?: string } | null;
}

export function analyzeStock(stockCode: string): Promise<AnalyzeResponse> {
  return postJson<AnalyzeResponse>("/api/v1/analysis/analyze", { stock_code: stockCode });
}

// ---------------------------------------------------------------------------
// 提醒
// ---------------------------------------------------------------------------

export interface AlertRule {
  id: number;
  name: string;
  target_scope: string;
  target: string;
  alert_type: string;
  parameters: Record<string, unknown>;
  severity: string;
  enabled: boolean;
  source: string;
  cooldown_policy: Record<string, unknown> | null;
  notification_policy: Record<string, unknown> | null;
  last_triggered_at: string | null;
  cooldown_until: string | null;
  cooldown_active: boolean;
  created_at: string | null;
  updated_at: string | null;
}

export interface AlertRuleInput {
  name?: string;
  target_scope?: string;
  target?: string;
  alert_type?: string;
  parameters?: Record<string, unknown>;
  severity?: string;
  enabled?: boolean;
  cooldown_policy?: Record<string, unknown> | null;
  notification_policy?: Record<string, unknown> | null;
}

export interface AlertTrigger {
  id: number;
  rule_id: number | null;
  target: string;
  observed_value: number | null;
  threshold: number | null;
  reason: string | null;
  data_source: string | null;
  data_timestamp: string | null;
  triggered_at: string | null;
  status: string;
  diagnostics: string | null;
}

export interface AlertNotification {
  id: number;
  trigger_id: number | null;
  channel: string;
  attempt: number;
  success: boolean;
  error_code: string | null;
  retryable: boolean;
  latency_ms: number | null;
  diagnostics: string | null;
  created_at: string | null;
}

export function fetchAlertRules(
  params: { enabled?: boolean; alert_type?: string; page?: number; page_size?: number } = {},
  signal?: AbortSignal,
): Promise<Page<AlertRule>> {
  return getJson<Page<AlertRule>>(`/api/v1/alerts/rules${query(params)}`, signal);
}

export function createAlertRule(input: AlertRuleInput): Promise<AlertRule> {
  return postJson<AlertRule>("/api/v1/alerts/rules", input);
}

export function updateAlertRule(ruleId: number, patch: AlertRuleInput): Promise<AlertRule> {
  return patchJson<AlertRule>(`/api/v1/alerts/rules/${ruleId}`, patch);
}

export function deleteAlertRule(ruleId: number): Promise<{ deleted: number }> {
  return deleteJson<{ deleted: number }>(`/api/v1/alerts/rules/${ruleId}`);
}

export function setAlertRuleEnabled(ruleId: number, enabled: boolean): Promise<AlertRule> {
  return postJson<AlertRule>(
    `/api/v1/alerts/rules/${ruleId}/${enabled ? "enable" : "disable"}`,
  );
}

export function testAlertRule(ruleId: number, context?: Record<string, unknown>): Promise<Record<string, unknown>> {
  return postJson<Record<string, unknown>>(
    `/api/v1/alerts/rules/${ruleId}/test`,
    context,
  );
}

export function fetchAlertTriggers(
  params: { rule_id?: number; target?: string; status?: string; page?: number; page_size?: number } = {},
  signal?: AbortSignal,
): Promise<Page<AlertTrigger>> {
  return getJson<Page<AlertTrigger>>(`/api/v1/alerts/triggers${query(params)}`, signal);
}

export function fetchAlertNotifications(
  params: { trigger_id?: number; channel?: string; success?: boolean; page?: number; page_size?: number } = {},
  signal?: AbortSignal,
): Promise<Page<AlertNotification>> {
  return getJson<Page<AlertNotification>>(`/api/v1/alerts/notifications${query(params)}`, signal);
}

// ---------------------------------------------------------------------------
// 组合
// ---------------------------------------------------------------------------

export interface PortfolioAccount {
  id: number;
  owner_id: string | null;
  name: string;
  broker: string | null;
  market: string;
  base_currency: string;
  is_active: boolean;
  created_at: string | null;
  updated_at: string | null;
}

export interface PortfolioPosition {
  symbol: string;
  market: string;
  currency: string;
  quantity: number;
  avg_cost: number;
  total_cost: number;
  last_price: number;
  market_value_base: number | null;
  unrealized_pnl_base: number | null;
  unrealized_pnl_pct: number | null;
  valuation_currency: string;
  price_source: string;
  price_provider: string | null;
  price_timestamp: string | null;
  price_date: string | null;
  price_stale: boolean;
  price_available: boolean;
}

export interface AccountSnapshot {
  account_id: number;
  account_name: string;
  owner_id: string | null;
  broker: string | null;
  market: string;
  base_currency: string;
  as_of: string;
  cost_method: string;
  total_cash: number | null;
  total_market_value: number | null;
  total_equity: number | null;
  realized_pnl: number | null;
  unrealized_pnl: number | null;
  fee_total: number | null;
  tax_total: number | null;
  fx_stale: boolean;
  positions: PortfolioPosition[];
  fx_rates: FxValuation[];
  data_quality: string;
}

export interface FxValuation {
  from_currency: string;
  to_currency: string;
  rate: number | null;
  date: string | null;
  source: string | null;
  updated_at: string | null;
  stale: boolean;
  inverse: boolean;
  quoted_from_currency: string | null;
  quoted_to_currency: string | null;
  quoted_rate: number | null;
}

export interface PortfolioSnapshot {
  as_of: string;
  cost_method: string;
  currency: string;
  account_count: number;
  total_cash: number | null;
  total_market_value: number | null;
  total_equity: number | null;
  realized_pnl: number | null;
  unrealized_pnl: number | null;
  fee_total: number | null;
  tax_total: number | null;
  fx_stale: boolean;
  data_quality: string;
  limitations: string[];
  accounts: AccountSnapshot[];
}

export interface RiskReport {
  as_of: string;
  account_id: number | null;
  cost_method: string;
  currency: string;
  thresholds: Record<string, number>;
  concentration: Record<string, unknown>;
  drawdown: Record<string, unknown>;
  stop_loss: Record<string, unknown>;
}

export interface PortfolioTrade {
  id: number;
  account_id: number;
  trade_uid: string | null;
  symbol: string;
  market: string;
  currency: string;
  trade_date: string;
  side: string;
  quantity: number;
  price: number;
  fee: number;
  tax: number;
  note: string | null;
  created_at: string | null;
}

export interface PortfolioTradeInput {
  account_id: number;
  symbol: string;
  trade_date: string;
  side: string;
  quantity: number;
  price: number;
  fee?: number;
  tax?: number;
  market?: string;
  currency?: string;
  trade_uid?: string;
  note?: string;
}

export interface CashEntry {
  id: number;
  account_id: number;
  event_date: string;
  direction: string;
  amount: number;
  currency: string;
  note: string | null;
  source_uid: string | null;
  created_at: string | null;
}

export interface CorporateAction {
  id: number;
  account_id: number;
  symbol: string;
  market: string;
  currency: string;
  effective_date: string;
  action_type: string;
  cash_dividend_per_share: number | null;
  split_ratio: number | null;
  note: string | null;
  created_at: string | null;
}

export interface CsvBroker {
  broker: string;
  aliases: string[];
  display_name: string | null;
}

export interface CsvImportRecord {
  trade_date: string;
  symbol: string;
  side: string;
  quantity: number;
  price: number;
  fee: number;
  tax: number;
  trade_uid: string | null;
  dedup_hash: string;
  currency: string | null;
}

export interface CsvParseResult {
  broker: string;
  record_count: number;
  skipped_count: number;
  error_count: number;
  records: CsvImportRecord[];
  errors: string[];
}

export interface CsvCommitResult {
  account_id: number;
  record_count: number;
  inserted_count: number;
  duplicate_count: number;
  failed_count: number;
  dry_run: boolean;
  errors: string[];
}

export function fetchPortfolioAccounts(signal?: AbortSignal): Promise<{ accounts: PortfolioAccount[] }> {
  return getJson<{ accounts: PortfolioAccount[] }>("/api/v1/portfolio/accounts", signal);
}

export function createPortfolioAccount(input: {
  name?: string;
  broker?: string;
  market?: string;
  base_currency?: string;
  owner_id?: string;
}): Promise<PortfolioAccount> {
  return postJson<PortfolioAccount>("/api/v1/portfolio/accounts", input);
}

export function fetchPortfolioSnapshot(
  params: { account_id?: number; as_of?: string; cost_method?: "fifo" | "avg" } = {},
  signal?: AbortSignal,
): Promise<PortfolioSnapshot> {
  return getJson<PortfolioSnapshot>(`/api/v1/portfolio/snapshot${query(params)}`, signal);
}

export function fetchPortfolioRisk(
  params: { account_id?: number; as_of?: string; cost_method?: "fifo" | "avg" } = {},
  signal?: AbortSignal,
): Promise<RiskReport> {
  return getJson<RiskReport>(`/api/v1/portfolio/risk${query(params)}`, signal);
}

export function fetchPortfolioTrades(
  params: { account_id?: number; side?: string; symbol?: string; page?: number; page_size?: number } = {},
  signal?: AbortSignal,
): Promise<Page<PortfolioTrade>> {
  return getJson<Page<PortfolioTrade>>(`/api/v1/portfolio/trades${query(params)}`, signal);
}

export function createPortfolioTrade(input: PortfolioTradeInput): Promise<{ id: number }> {
  return postJson<{ id: number }>("/api/v1/portfolio/trades", input);
}

export function deletePortfolioTrade(tradeId: number): Promise<{ deleted: number }> {
  return deleteJson<{ deleted: number }>(`/api/v1/portfolio/trades/${tradeId}`);
}

export function fetchCashLedger(
  params: { account_id?: number; page?: number; page_size?: number } = {},
  signal?: AbortSignal,
): Promise<Page<CashEntry>> {
  return getJson<Page<CashEntry>>(`/api/v1/portfolio/cash-ledger${query(params)}`, signal);
}

export function fetchCorporateActions(
  params: { account_id?: number; page?: number; page_size?: number } = {},
  signal?: AbortSignal,
): Promise<Page<CorporateAction>> {
  return getJson<Page<CorporateAction>>(`/api/v1/portfolio/corporate-actions${query(params)}`, signal);
}

export function createCashEntry(input: {
  account_id: number;
  event_date: string;
  direction: string;
  amount: number;
  currency?: string;
  note?: string;
}): Promise<{ id: number }> {
  return postJson<{ id: number }>("/api/v1/portfolio/cash-ledger", input);
}

export function deleteCashEntry(entryId: number): Promise<{ deleted: number }> {
  return deleteJson<{ deleted: number }>(`/api/v1/portfolio/cash-ledger/${entryId}`);
}

export function createCorporateAction(input: {
  account_id: number;
  symbol: string;
  effective_date: string;
  action_type: string;
  market?: string;
  currency?: string;
  cash_dividend_per_share?: number;
  split_ratio?: number;
  note?: string;
}): Promise<{ id: number }> {
  return postJson<{ id: number }>("/api/v1/portfolio/corporate-actions", input);
}

export function deleteCorporateAction(actionId: number): Promise<{ deleted: number }> {
  return deleteJson<{ deleted: number }>(`/api/v1/portfolio/corporate-actions/${actionId}`);
}

export function fetchCsvBrokers(signal?: AbortSignal): Promise<{ brokers: CsvBroker[] }> {
  return getJson<{ brokers: CsvBroker[] }>("/api/v1/portfolio/imports/csv/brokers", signal);
}

export function parseCsvImport(input: {
  broker: string;
  content_base64: string;
}): Promise<CsvParseResult> {
  return postJson<CsvParseResult>("/api/v1/portfolio/imports/csv/parse-json", input);
}

export function commitCsvImport(input: {
  broker: string;
  content_base64: string;
  account_id: number;
  dry_run: boolean;
}): Promise<CsvCommitResult> {
  return postJson<CsvCommitResult>("/api/v1/portfolio/imports/csv/commit-json", input);
}

// ---------------------------------------------------------------------------
// 组合导入格式（flex / xlsx / text）
// ---------------------------------------------------------------------------

export interface PortfolioImportFormat {
  format: string;
  available?: boolean;
  brokers?: string[] | null;
  description?: string | null;
}

export type PortfolioImportInput = {
  broker?: string;
  content_base64?: string;
  content?: string;
  account_id?: number;
  dry_run?: boolean;
};

export function fetchPortfolioImportFormats(
  signal?: AbortSignal,
): Promise<{ formats: PortfolioImportFormat[] }> {
  return getJson<{ formats: PortfolioImportFormat[] }>("/api/v1/portfolio/imports/formats", signal);
}

export function parsePortfolioImport(
  format: string,
  input: PortfolioImportInput,
): Promise<CsvParseResult> {
  return postJson<CsvParseResult>(
    `/api/v1/portfolio/imports/${encodeURIComponent(format)}/parse-json`,
    input,
  );
}

export function commitPortfolioImport(
  format: string,
  input: PortfolioImportInput & { account_id: number; dry_run: boolean },
): Promise<CsvCommitResult> {
  return postJson<CsvCommitResult>(
    `/api/v1/portfolio/imports/${encodeURIComponent(format)}/commit-json`,
    input,
  );
}

// ---------------------------------------------------------------------------
// 回测
// ---------------------------------------------------------------------------

export interface BacktestSummary {
  scope: string;
  code: string | null;
  eval_window_days: number;
  engine_version: string;
  total_evaluations: number;
  completed_count: number;
  insufficient_count: number;
  long_count: number;
  cash_count: number;
  win_count: number;
  loss_count: number;
  neutral_count: number;
  direction_accuracy_pct: number | null;
  win_rate_pct: number | null;
  neutral_rate_pct: number | null;
  avg_stock_return_pct: number | null;
  avg_simulated_return_pct: number | null;
  stop_loss_trigger_rate: number | null;
  take_profit_trigger_rate: number | null;
  ambiguous_rate?: number | null;
}

export interface BacktestResultItem {
  analysis_history_id: number;
  analysis_query_id: string | null;
  analysis_created_at: string | null;
  code: string;
  stock_name: string | null;
  analysis_date: string | null;
  eval_window_days: number;
  engine_version: string;
  eval_status: string;
  evaluated_at: string | null;
  operation_advice: string | null;
  position_recommendation: string | null;
  start_price: number | null;
  end_close: number | null;
  max_high: number | null;
  min_low: number | null;
  stock_return_pct: number | null;
  actual_return_pct: number | null;
  actual_movement: string | null;
  direction_expected: string | null;
  direction_correct: boolean | null;
  outcome: string | null;
  stop_loss: number | null;
  take_profit: number | null;
  hit_stop_loss: boolean | null;
  hit_take_profit: boolean | null;
  first_hit: string | null;
  first_hit_date: string | null;
  first_hit_trading_days: number | null;
  simulated_entry_price: number | null;
  simulated_exit_price: number | null;
  simulated_exit_reason: string | null;
  simulated_return_pct: number | null;
}

export interface BacktestResultPage {
  total: number;
  page: number;
  limit: number;
  items: BacktestResultItem[];
}

export interface BacktestRunStats {
  processed: number;
  saved: number;
  completed: number;
  insufficient: number;
  errors: number;
  applied_eval_window_days: number;
  message: string | null;
  diagnostics: Record<string, unknown>;
}

export interface BacktestStrategy {
  id: string;
  label: string;
  description: string;
}

export interface ParameterizedBacktestParams {
  strategy: string;
  fast_period: number;
  slow_period: number;
  rsi_period: number;
  rsi_buy_below: number;
  rsi_sell_above: number;
  initial_cash: number;
  commission_bps: number;
  slippage_bps: number;
  position_pct: number;
  risk_free_rate_pct: number;
  symbol: string;
}

export interface ParameterizedBar {
  date: string;
  open: number;
  high: number;
  low: number;
  close: number;
  volume: number;
}

export interface ParameterizedTrade {
  entry_date: string;
  exit_date: string;
  entry_price: number;
  exit_price: number;
  quantity: number;
  pnl: number;
  return_pct: number;
  holding_days: number;
  exit_reason: string;
}

export interface EquityPoint {
  date: string;
  equity: number;
  benchmark: number;
  drawdown_pct: number;
}

export interface BacktestAssumption {
  key: string;
  value: string;
}

export interface ParameterizedResult {
  symbol: string;
  strategy: string;
  start_date: string | null;
  end_date: string | null;
  params: ParameterizedBacktestParams;
  initial_cash: number;
  final_equity: number;
  total_return_pct: number;
  annualized_return_pct: number;
  benchmark_return_pct: number;
  excess_return_pct: number;
  max_drawdown_pct: number;
  sharpe_ratio: number | null;
  sortino_ratio: number | null;
  calmar_ratio: number | null;
  volatility_pct: number;
  win_rate_pct: number | null;
  profit_factor: number | null;
  trade_count: number;
  trades: ParameterizedTrade[];
  equity_curve: EquityPoint[];
  monthly_returns: Record<string, number>;
  assumptions: BacktestAssumption[];
  warnings: string[];
}

export function fetchBacktestResults(
  params: {
    code?: string;
    eval_window_days?: number;
    analysis_date_from?: string;
    analysis_date_to?: string;
    page?: number;
    limit?: number;
  } = {},
  signal?: AbortSignal,
): Promise<BacktestResultPage> {
  return getJson<BacktestResultPage>(`/api/v1/backtest/results${query(params)}`, signal);
}

export function runBacktest(input: Record<string, unknown>): Promise<BacktestRunStats> {
  return postJson<BacktestRunStats>("/api/v1/backtest/run", input);
}

export function fetchBacktestPerformance(
  params: { eval_window_days?: number; engine_version?: string } = {},
  signal?: AbortSignal,
): Promise<BacktestSummary> {
  return getJson<BacktestSummary>(`/api/v1/backtest/performance${query(params)}`, signal);
}

export function fetchBacktestStrategies(signal?: AbortSignal): Promise<{ strategies: BacktestStrategy[] }> {
  return getJson<{ strategies: BacktestStrategy[] }>("/api/v1/backtest/strategies", signal);
}

export function fetchBacktestStockPerformance(
  code: string,
  params: { eval_window_days?: number; engine_version?: string } = {},
  signal?: AbortSignal,
): Promise<BacktestSummary> {
  return getJson<BacktestSummary>(
    `/api/v1/backtest/performance/${encodeURIComponent(code.trim())}${query(params)}`,
    signal,
  );
}

export function runParameterizedBacktest(input: {
  bars: ParameterizedBar[];
  params: Partial<ParameterizedBacktestParams>;
}): Promise<ParameterizedResult> {
  return postJson<ParameterizedResult>("/api/v1/backtest/parameterized", input);
}

// ---------------------------------------------------------------------------
// 决策信号
// ---------------------------------------------------------------------------

export interface DecisionSignal {
  id: number;
  stock_code: string;
  stock_name: string | null;
  market: string;
  source_type: string;
  source_agent: string | null;
  source_report_id: number | null;
  trace_id: string | null;
  decision_profile: string | null;
  market_phase: string | null;
  trigger_source: string;
  action: string;
  action_label: string | null;
  confidence: number | null;
  score: number | null;
  horizon: string | null;
  entry_low: number | null;
  entry_high: number | null;
  stop_loss: number | null;
  target_price: number | null;
  invalidation: string | null;
  watch_conditions: string | null;
  reason: string | null;
  risk_summary: string | null;
  catalyst_summary: string | null;
  evidence: Record<string, unknown> | null;
  data_quality_summary: Record<string, unknown> | null;
  plan_quality: string;
  status: string;
  expires_at: string | null;
  created_at: string | null;
  updated_at: string | null;
  metadata: Record<string, unknown> | null;
}

export interface SignalOutcome {
  id: number;
  signal_id: number;
  horizon: string;
  engine_version: string;
  eval_status: string;
  outcome: string | null;
  direction_expected: string | null;
  direction_correct: boolean | null;
  unable_reason: string | null;
  anchor_date: string | null;
  eval_window_days: number | null;
  start_price: number | null;
  end_close: number | null;
  max_high: number | null;
  min_low: number | null;
  stock_return_pct: number | null;
  action: string | null;
  market: string | null;
  market_phase: string | null;
  source_type: string | null;
  source_agent: string | null;
  plan_quality: string | null;
}

export interface OutcomeRunResult {
  items: SignalOutcome[];
  evaluated: number;
  created: number;
  updated: number;
  skipped: number;
  engine_version: string;
}

export type DecisionProfile = "conservative" | "balanced" | "aggressive";

export interface ReassessInput {
  source_report_id: number;
  decision_profile: DecisionProfile;
  persist: boolean;
}

export interface ReassessResponse {
  preview: Record<string, unknown> | null;
  item: DecisionSignal | null;
  created: boolean;
  persist_status: string | null;
  warnings: unknown[];
  blocked_reason: string | null;
}

export function runDecisionSignalOutcomes(signalId: number): Promise<OutcomeRunResult> {
  return postJson<OutcomeRunResult>("/api/v1/decision-signals/outcomes/run", { signal_id: signalId });
}

export function reassessDecisionSignal(input: ReassessInput): Promise<ReassessResponse> {
  return postJson<ReassessResponse>("/api/v1/decision-signals/reassess", input);
}

export interface SignalFeedback {
  signal_id: number;
  feedback_value: string | null;
  reason_code: string | null;
  note: string | null;
  source: string | null;
  created_at: string | null;
  updated_at: string | null;
}

export interface SignalReview {
  stock_code: string;
  scope: string;
  sample_size: number;
  completed: number;
  hit_rate_pct: number | null;
  avg_return_pct: number | null;
  common_miss_reasons: string[];
  confidence_adjustment: string;
  notes: string;
}

export function fetchDecisionSignals(
  params: {
    stock_code?: string;
    market?: string;
    action?: string;
    status?: string;
    page?: number;
    page_size?: number;
  } = {},
  signal?: AbortSignal,
): Promise<Page<DecisionSignal>> {
  return getJson<Page<DecisionSignal>>(`/api/v1/decision-signals${query(params)}`, signal);
}

export function fetchDecisionSignal(signalId: number, signal?: AbortSignal): Promise<DecisionSignal> {
  return getJson<DecisionSignal>(`/api/v1/decision-signals/${signalId}`, signal);
}

export function createDecisionSignal(input: Record<string, unknown>): Promise<{ item: DecisionSignal; created: boolean }> {
  return postJson("/api/v1/decision-signals", input);
}

export function updateDecisionSignalStatus(signalId: number, status: string): Promise<DecisionSignal> {
  return patchJson<DecisionSignal>(`/api/v1/decision-signals/${signalId}/status`, { status });
}

export function fetchSignalFeedback(signalId: number, signal?: AbortSignal): Promise<SignalFeedback> {
  return getJson<SignalFeedback>(`/api/v1/decision-signals/${signalId}/feedback`, signal);
}

export function putSignalFeedback(
  signalId: number,
  input: { feedback_value?: string; reason_code?: string; note?: string },
): Promise<SignalFeedback> {
  return putJson<SignalFeedback>(`/api/v1/decision-signals/${signalId}/feedback`, input);
}

export function fetchSignalOutcomes(
  params: { signal_id?: number; horizon?: string; outcome?: string; page?: number; page_size?: number } = {},
  signal?: AbortSignal,
): Promise<Page<SignalOutcome>> {
  return getJson<Page<SignalOutcome>>(`/api/v1/decision-signals/outcomes${query(params)}`, signal);
}

export function fetchOutcomeStats(
  params: { horizons?: string; engine_version?: string; statuses?: string } = {},
  signal?: AbortSignal,
): Promise<Record<string, unknown>> {
  return getJson<Record<string, unknown>>(`/api/v1/decision-signals/outcomes/stats${query(params)}`, signal);
}

export function fetchStockReview(stockCode: string, signal?: AbortSignal): Promise<SignalReview> {
  return getJson<SignalReview>(
    `/api/v1/decision-signals/stocks/${encodeURIComponent(stockCode)}/review`,
    signal,
  );
}

// ---------------------------------------------------------------------------
// 分析历史 / 市场情绪（analysis-core）
// ---------------------------------------------------------------------------

export interface HistoryItem {
  id: number | null;
  query_id: string;
  stock_code: string;
  stock_name: string | null;
  report_type: string | null;
  region: string | null;
  trend_prediction: string | null;
  analysis_summary: string | null;
  sentiment_score: number | null;
  operation_advice: string | null;
  action: string | null;
  action_label: string | null;
  current_price: number | null;
  change_pct: number | null;
  volume_ratio: number | null;
  turnover_rate: number | null;
  model_used: string | null;
  created_at: string | null;
  asset_type: string | null;
}

export interface HistoryList {
  total: number;
  page: number;
  limit: number;
  items: HistoryItem[];
}

export function fetchAnalysisHistory(
  params: {
    stock_code?: string;
    report_type?: string;
    start_date?: string;
    end_date?: string;
    page?: number;
    limit?: number;
  } = {},
  signal?: AbortSignal,
): Promise<HistoryList> {
  return getJson<HistoryList>(`/api/v1/history${query(params)}`, signal);
}

export function fetchHistoryMarkdown(recordId: number | string, signal?: AbortSignal): Promise<{ content: string }> {
  return getJson<{ content: string }>(`/api/v1/history/${recordId}/markdown`, signal);
}

export function deleteAnalysisHistory(recordId: number | string): Promise<{ deleted: number }> {
  return deleteJson<{ deleted: number }>(`/api/v1/history/${recordId}`);
}

// ---------------------------------------------------------------------------
// 智能选股（screening-core）
// ---------------------------------------------------------------------------

export interface ScreeningStrategyStyle {
  risk_profile: string;
  holding_period: string;
  execution_style: string;
  market_regime: string;
  capital_profile: string;
  ui_badge: string;
}

export interface ScreeningStrategyInfo {
  name: string;
  display_name: string;
  description: string;
  version: string;
  category: string;
  tags: string[];
  market_scope: string[];
  analysis_skills: string[];
  requires_daily_features: boolean;
  data_requirements: string[];
  required_snapshot_fields: string[];
  required_daily_fields: string[];
  active_filters: string[];
  factor_weights: [string, number][];
  profile_keys: Record<string, string[]>;
  style: ScreeningStrategyStyle;
}

export interface ScreeningFactorScores {
  [factor: string]: number;
}

export interface ScreeningPick {
  rank: number;
  code: string;
  name: string;
  final_score: number;
  screen_score: number;
  llm_score: number | null;
  ranking_reason: string;
  risk_summary: string;
  price: number;
  change_pct: number;
  amount: number;
  total_mv: number | null;
  turnover_rate: number | null;
  volume_ratio: number | null;
  pe_ratio: number | null;
  pb_ratio: number | null;
  industry: string;
  concepts: string;
  risk_score: number | null;
  risk_level: string;
  risk_penalty: number;
  risk_flags: string[];
  excluded_by_risk: boolean;
  portfolio_penalty: number;
  portfolio_flags: string[];
  post_analysis_status: Record<string, string>;
  post_analysis_summaries: Record<string, string>;
  post_analysis_score_deltas: Record<string, number>;
  post_analysis_tags: string[];
  factor_scores: ScreeningFactorScores;
  industry_heat_score: number | null;
  concept_heat_score: number | null;
  board_heat_state: string;
  board_heat_summary: string;
  macd_status: string;
  rsi_status: string;
  volume_ratio_20d: number | null;
  daily_quality_score: number | null;
  daily_quality_flags: string;
  daily_source: string;
  llm_confidence: number | null;
  llm_sector: string;
  llm_theme: string;
  llm_thesis: string;
  llm_risks: string[];
  llm_catalysts: string[];
}

export interface ScreeningResult {
  strategy: string;
  market: string;
  strategy_version: string;
  strategy_category: string;
  analysis_skills: string[];
  effective_factor_weights: [string, number][];
  snapshot_count: number;
  after_filter_count: number;
  picks: ScreeningPick[];
  run_id: string;
  llm_ranked: boolean;
  ranking_mode: string;
  degradation: string[];
  snapshot_source: string;
  source_errors: string[];
  post_analyzers: string[];
  daily_enriched: boolean;
  daily_enrich_count: number;
  risk_enabled: boolean;
  portfolio_diversity_enabled: boolean;
  portfolio_concentration_notes: string[];
  result_variant_applied: boolean;
  result_variant_pool_size: number;
  result_variant_rotated_slots: number;
}

export interface ScreeningCheckItem {
  filter: string;
  field: string;
  source_field: string | null;
  threshold: unknown;
  current_value: unknown;
  status: string;
  passed: boolean | null;
  missing_reason: string | null;
}

export interface ScreeningCheckResult {
  strategy: string;
  strategy_version: string;
  market: string;
  provenance: string;
  passed: boolean;
  checks: ScreeningCheckItem[];
}

export interface ScreeningRunSummary {
  run_id: string;
  strategy: string;
  market: string;
  snapshot_count: number | null;
  after_filter_count: number | null;
  candidate_count: number;
  created_at: string;
}

export interface ScreeningRunDetail {
  run_id: string;
  strategy: string;
  market: string;
  snapshot_source: string | null;
  snapshot_count: number | null;
  after_filter_count: number | null;
  candidate_count: number;
  llm_ranked: boolean | null;
  daily_enriched: boolean | null;
  created_at: string;
  result: ScreeningResult | null;
}

export function fetchScreeningStrategies(signal?: AbortSignal): Promise<{ strategies: ScreeningStrategyInfo[] }> {
  return getJson<{ strategies: ScreeningStrategyInfo[] }>("/api/v1/screening/strategies", signal);
}

export function checkScreeningHardFilters(input: {
  strategy?: string;
  market: string;
  snapshot: Record<string, unknown>;
}): Promise<ScreeningCheckResult> {
  return postJson<ScreeningCheckResult>("/api/v1/screening/screen/check", input);
}

export function runScreening(input: {
  strategy: string;
  market: string;
  max_results?: number;
  variant_seed?: string;
  rows: Record<string, unknown>[];
  post_analyzers?: string[];
  risk_enabled?: boolean;
  portfolio_diversity_enabled?: boolean;
}): Promise<ScreeningResult> {
  return postJson<ScreeningResult>("/api/v1/screening/screen", input);
}

export function fetchScreeningHistory(
  params: { limit?: number } = {},
  signal?: AbortSignal,
): Promise<{ runs: ScreeningRunSummary[] }> {
  return getJson<{ runs: ScreeningRunSummary[] }>(`/api/v1/screening/history${query(params)}`, signal);
}

export function fetchScreeningRun(runId: string, signal?: AbortSignal): Promise<ScreeningRunDetail> {
  return getJson<ScreeningRunDetail>(`/api/v1/screening/history/${encodeURIComponent(runId)}`, signal);
}

export interface ScreeningSavedView {
  id: number | string;
  name: string;
  strategy: string;
  market: string;
  params: Record<string, unknown>;
  created_at?: string | null;
  updated_at?: string | null;
}

export function fetchScreeningViews(
  signal?: AbortSignal,
): Promise<{ views: ScreeningSavedView[] }> {
  return getJson<{ views: ScreeningSavedView[] }>("/api/v1/screening/views", signal);
}

export function createScreeningView(input: {
  name: string;
  strategy?: string;
  market?: string;
  params: Record<string, unknown>;
}): Promise<ScreeningSavedView> {
  return postJson<ScreeningSavedView>("/api/v1/screening/views", input);
}

export function deleteScreeningView(viewId: number | string): Promise<{ deleted: number }> {
  return deleteJson<{ deleted: number }>(
    `/api/v1/screening/views/${encodeURIComponent(String(viewId))}`,
  );
}

// ---------------------------------------------------------------------------
// 策略问股（agent-core）
// ---------------------------------------------------------------------------

export interface AgentStrategy {
  id: string;
  name: string;
  description: string;
  category?: string | null;
  source?: "builtin" | "custom" | string | null;
}

export interface AgentStrategies {
  strategies: AgentStrategy[];
  default_strategy_id: string;
}

export interface AgentStatus {
  backend: string;
  available: boolean;
  experimental: boolean;
  version?: string | null;
  error_code?: string | null;
  message?: string | null;
}

export interface AgentSessionItem {
  session_id: string;
  title: string;
  message_count: number;
  created_at?: string | null;
  last_active?: string | null;
}

export interface AgentChatMessage {
  role: string;
  content: string;
  created_at?: string | null;
  [key: string]: unknown;
}

export interface AgentSessionDetail {
  session_id: string;
  messages: AgentChatMessage[];
  session_state?: { selected_skill_ids?: string[] | null };
  active_stock_context?: Record<string, unknown> | null;
  session_state_version?: number;
  session_generation?: string | null;
}

export interface AgentChatResponse {
  success: boolean;
  content: string;
  session_id: string;
  error?: string | null;
  total_steps?: number;
}

export function fetchAgentStrategies(signal?: AbortSignal): Promise<AgentStrategies> {
  return getJson<AgentStrategies>("/api/v1/agent/strategies", signal);
}

export function fetchAgentStatus(signal?: AbortSignal): Promise<AgentStatus> {
  return getJson<AgentStatus>("/api/v1/agent/status", signal);
}

export function fetchAgentSessions(
  params: { limit?: number } = {},
  signal?: AbortSignal,
): Promise<{ sessions: AgentSessionItem[] }> {
  return getJson<{ sessions: AgentSessionItem[] }>(`/api/v1/agent/chat/sessions${query(params)}`, signal);
}

export function fetchAgentSessionMessages(
  sessionId: string,
  signal?: AbortSignal,
): Promise<AgentSessionDetail> {
  return getJson<AgentSessionDetail>(
    `/api/v1/agent/chat/sessions/${encodeURIComponent(sessionId)}`,
    signal,
  );
}

export function deleteAgentSession(sessionId: string): Promise<{ deleted: number }> {
  return deleteJson<{ deleted: number }>(
    `/api/v1/agent/chat/sessions/${encodeURIComponent(sessionId)}`,
  );
}

export async function exportAgentSession(
  sessionId: string,
  format: "markdown" | "json" = "markdown",
): Promise<string> {
  const response = await fetch(
    `${apiBase()}/api/v1/agent/chat/sessions/${encodeURIComponent(sessionId)}/export?format=${format}`,
    {
      method: "GET",
      headers: {
        Accept: format === "json" ? "application/json" : "text/markdown, text/plain;q=0.9, application/json;q=0.8",
      },
      credentials: "include",
    },
  );
  if (!response.ok) {
    throw await parseError(response);
  }
  const text = await response.text();
  if (format === "json") {
    try {
      return JSON.stringify(JSON.parse(text), null, 2);
    } catch {
      return text;
    }
  }
  return text;
}

export function createAgentStrategy(input: {
  name: string;
  yaml: string;
}): Promise<AgentStrategy> {
  return postJson<AgentStrategy>("/api/v1/agent/strategies", input);
}

export function deleteAgentStrategy(name: string): Promise<{ deleted: number }> {
  return deleteJson<{ deleted: number }>(
    `/api/v1/agent/strategies/${encodeURIComponent(name)}`,
  );
}

export interface AgentRun {
  run_id: string;
  session_id: string;
  status: "queued" | "running" | "succeeded" | "failed" | string;
  content?: string | null;
  error?: string | null;
}

export function createAgentRun(input: {
  message: string;
  session_id?: string | null;
  skills?: string[] | null;
}): Promise<AgentRun> {
  return postJson<AgentRun>("/api/v1/agent/runs", {
    message: input.message,
    ...(input.session_id ? { session_id: input.session_id } : {}),
    ...(input.skills && input.skills.length ? { skills: input.skills } : {}),
  });
}

export function fetchAgentRun(runId: string, signal?: AbortSignal): Promise<AgentRun> {
  return getJson<AgentRun>(`/api/v1/agent/runs/${encodeURIComponent(runId)}`, signal);
}

export function fetchAgentRuns(
  params: { session_id?: string; limit?: number } = {},
  signal?: AbortSignal,
): Promise<{ runs: AgentRun[] }> {
  return getJson<{ runs: AgentRun[] }>(`/api/v1/agent/runs${query(params)}`, signal);
}

export interface AgentOrchestrateRole {
  name: string;
  instruction?: string;
}

export interface AgentOrchestrateRound {
  role: string;
  content: string;
  error?: string | null;
}

export interface AgentOrchestrateResult {
  synthesis: string;
  rounds: AgentOrchestrateRound[];
  session_id: string;
}

export function orchestrateAgent(input: {
  message: string;
  session_id?: string | null;
  skills?: string[] | null;
  roles?: AgentOrchestrateRole[];
}): Promise<AgentOrchestrateResult> {
  return postJson<AgentOrchestrateResult>("/api/v1/agent/orchestrate", {
    message: input.message,
    ...(input.session_id ? { session_id: input.session_id } : {}),
    ...(input.skills && input.skills.length ? { skills: input.skills } : {}),
    ...(input.roles && input.roles.length ? { roles: input.roles } : {}),
  });
}

export function sendAgentChat(input: {
  message: string;
  session_id?: string | null;
  skills?: string[] | null;
  request_id?: string;
  context?: Record<string, unknown>;
}): Promise<AgentChatResponse> {
  return postJson<AgentChatResponse>("/api/v1/agent/chat", {
    message: input.message,
    ...(input.session_id ? { session_id: input.session_id } : {}),
    ...(input.skills && input.skills.length ? { skills: input.skills } : {}),
    ...(input.request_id ? { request_id: input.request_id } : {}),
    ...(input.context ? { context: input.context } : {}),
  });
}

export interface AgentStreamEvent {
  type: string;
  threadId?: string;
  runId?: string;
  messageId?: string;
  role?: string;
  delta?: string;
  toolCallId?: string;
  toolCallName?: string;
  parentMessageId?: string;
  activityType?: string;
  content?: unknown;
  replace?: boolean;
  message?: string;
  code?: string;
  [key: string]: unknown;
}

export interface AgentStreamHandlers {
  onEvent: (event: AgentStreamEvent) => void;
}

export interface AgentChatInput {
  message: string;
  session_id?: string | null;
  skills?: string[] | null;
  request_id?: string;
  context?: Record<string, unknown>;
}

function agentChatBody(input: AgentChatInput): Record<string, unknown> {
  return {
    message: input.message,
    ...(input.session_id ? { session_id: input.session_id } : {}),
    ...(input.skills && input.skills.length ? { skills: input.skills } : {}),
    ...(input.request_id ? { request_id: input.request_id } : {}),
    ...(input.context ? { context: input.context } : {}),
  };
}

/** Emits one parsed JSON value as AG-UI events, expanding ChatResponse fallbacks. */
function emitAgentEvents(value: unknown, onEvent: (event: AgentStreamEvent) => void) {
  if (Array.isArray(value)) {
    for (const item of value) emitAgentEvents(item, onEvent);
    return;
  }
  if (!value || typeof value !== "object") return;
  const obj = value as Record<string, unknown>;
  if (typeof obj.type === "string") {
    onEvent(obj as AgentStreamEvent);
    return;
  }
  // Non-streaming fallback: a plain ChatResponse ({success, content, session_id}).
  if (typeof obj.content === "string") {
    const messageId = "fallback-1";
    onEvent({ type: "TEXT_MESSAGE_START", messageId, role: "assistant" });
    if (obj.content) onEvent({ type: "TEXT_MESSAGE_CONTENT", messageId, delta: obj.content });
    onEvent({ type: "TEXT_MESSAGE_END", messageId });
    if (obj.success === false && obj.error) {
      onEvent({
        type: "RUN_ERROR",
        message: String(obj.error),
        code: "run_error",
        threadId: typeof obj.session_id === "string" ? obj.session_id : undefined,
      });
    } else {
      onEvent({
        type: "RUN_FINISHED",
        threadId: typeof obj.session_id === "string" ? obj.session_id : undefined,
        runId: "",
      });
    }
  }
}

function isAbortError(error: unknown): boolean {
  return (
    (error instanceof Error && error.name === "AbortError") ||
    (typeof DOMException !== "undefined" && error instanceof DOMException && error.name === "AbortError")
  );
}

/**
 * Runs one AG-UI 1.0 agent turn over POST `/api/v1/agent/chat/stream` and
 * dispatches every parsed SSE event to `handlers.onEvent`. SSE framing is
 * parsed incrementally so chunks may split anywhere (lines, multi-line `data:`,
 * comments, CRLF). Non-SSE responses (plain JSON) are accepted as a fallback.
 * Non-2xx answers throw `ApiError` with the HTTP status.
 */
export async function streamRun(
  input: AgentChatInput,
  handlers: AgentStreamHandlers,
  signal?: AbortSignal,
): Promise<void> {
  if (signal?.aborted) {
    throw new DOMException("aborted", "AbortError");
  }
  const response = await fetch(`${apiBase()}/api/v1/agent/chat/stream`, {
    method: "POST",
    headers: {
      Accept: "text/event-stream, application/json",
      "Content-Type": "application/json",
    },
    body: JSON.stringify(agentChatBody(input)),
    signal,
    credentials: "include",
  });
  if (!response.ok) {
    throw await parseError(response);
  }
  const onEvent = handlers.onEvent;
  const contentType = (response.headers.get("content-type") ?? "").toLowerCase();
  if (!contentType.includes("text/event-stream")) {
    const text = await response.text();
    if (!text.trim()) return;
    let parsed: unknown;
    try {
      parsed = JSON.parse(text);
    } catch {
      throw new ApiError(response.status, "invalid_response", "服务端响应不是有效的 SSE 或 JSON");
    }
    emitAgentEvents(parsed, onEvent);
    return;
  }
  if (!response.body) {
    const text = await response.text();
    if (!text.trim()) return;
    for (const line of text.split(/\r\n|\n|\r/)) {
      const trimmed = line.trim();
      if (trimmed.startsWith("data:")) {
        const payload = trimmed.slice(5).trim();
        if (!payload || payload === "[DONE]") continue;
        try {
          emitAgentEvents(JSON.parse(payload), onEvent);
        } catch {
          // Ignore malformed frames.
        }
      }
    }
    return;
  }

  const reader = response.body.getReader();
  const decoder = new TextDecoder();
  let pending = "";
  const dataLines: string[] = [];

  const dispatchFrame = () => {
    if (dataLines.length === 0) return;
    const payload = dataLines.join("\n").trim();
    dataLines.length = 0;
    if (!payload || payload === "[DONE]") return;
    let parsed: unknown;
    try {
      parsed = JSON.parse(payload);
    } catch {
      return;
    }
    emitAgentEvents(parsed, onEvent);
  };

  const consumeLine = (line: string) => {
    if (line === "") {
      dispatchFrame();
      return;
    }
    if (line.startsWith(":")) return;
    const colon = line.indexOf(":");
    const field = colon === -1 ? line : line.slice(0, colon);
    let value = colon === -1 ? "" : line.slice(colon + 1);
    if (value.startsWith(" ")) value = value.slice(1);
    if (field === "data") dataLines.push(value);
  };

  const consumeText = (flush: boolean) => {
    while (true) {
      const match = /\r\n|\n|\r/.exec(pending);
      if (!match) break;
      if (match[0] === "\r" && match.index === pending.length - 1 && !flush) break;
      const line = pending.slice(0, match.index);
      pending = pending.slice(match.index + match[0].length);
      consumeLine(line);
    }
    if (flush) {
      if (pending.length > 0) {
        consumeLine(pending);
        pending = "";
      }
      dispatchFrame();
    }
  };

  const cancelOnAbort = () => {
    reader.cancel().catch(() => {});
  };
  signal?.addEventListener("abort", cancelOnAbort, { once: true });
  try {
    while (true) {
      const { done, value } = await reader.read();
      if (done) break;
      if (signal?.aborted) {
        throw new DOMException("aborted", "AbortError");
      }
      if (value) {
        pending += decoder.decode(value, { stream: true });
        consumeText(false);
      }
    }
    if (signal?.aborted) {
      throw new DOMException("aborted", "AbortError");
    }
    pending += decoder.decode();
    consumeText(true);
  } catch (error) {
    if (signal?.aborted || isAbortError(error)) {
      throw error instanceof Error ? error : new DOMException("aborted", "AbortError");
    }
    throw error;
  } finally {
    signal?.removeEventListener("abort", cancelOnAbort);
    try {
      await reader.releaseLock();
    } catch {
      // Already released or cancelled.
    }
  }
}

// ---------------------------------------------------------------------------
// Token 用量（usage-core）
// ---------------------------------------------------------------------------

export type UsagePeriod = "today" | "month" | "all";

export interface UsageCallTypeRow {
  call_type: string;
  calls: number;
  prompt_tokens: number;
  completion_tokens: number;
  total_tokens: number;
}

export interface UsageModelRow {
  model: string;
  calls: number;
  prompt_tokens: number;
  completion_tokens: number;
  total_tokens: number;
  max_total_tokens: number;
}

export interface UsageSummary {
  period: string;
  from_date: string;
  to_date: string;
  total_calls: number;
  total_prompt_tokens: number;
  total_completion_tokens: number;
  total_tokens: number;
  by_call_type: UsageCallTypeRow[];
  by_model: UsageModelRow[];
}

export interface UsageRecord {
  id: number | string;
  called_at: string;
  call_type: string;
  model: string;
  provider?: string | null;
  stock_code?: string | null;
  prompt_tokens: number;
  completion_tokens: number;
  total_tokens: number;
  latency_ms: number | null;
  status: string;
  error_code?: string | null;
}

export interface UsageDashboard extends UsageSummary {
  recent_calls: UsageRecord[];
}

export function fetchUsageSummary(
  period: UsagePeriod = "month",
  signal?: AbortSignal,
): Promise<UsageSummary> {
  return getJson<UsageSummary>(`/api/v1/usage/summary${query({ period })}`, signal);
}

export function fetchUsageDashboard(
  period: UsagePeriod = "month",
  limit = 50,
  signal?: AbortSignal,
): Promise<UsageDashboard> {
  return getJson<UsageDashboard>(
    `/api/v1/usage/dashboard${query({ period, limit })}`,
    signal,
  );
}

// ---------------------------------------------------------------------------
// 通知渠道（notify-core）
// ---------------------------------------------------------------------------

export interface NotifyChannelInfo {
  id: string;
  display_name?: string | null;
  configured: boolean;
}

export function fetchNotifyChannels(
  signal?: AbortSignal,
): Promise<{ channels: NotifyChannelInfo[] }> {
  return getJson<{ channels: NotifyChannelInfo[] }>("/api/v1/notify/channels", signal);
}

export interface NotifyAttempt {
  channel: string;
  success: boolean;
  error_code?: string | null;
  retryable?: boolean;
  attempts?: number;
  diagnostics?: string | null;
}

export interface NotifyTestResult {
  delivered?: boolean;
  suppressed?: string | null;
  attempts?: NotifyAttempt[];
  [key: string]: unknown;
}

export function testNotifyChannel(input: {
  channel: string;
  title?: string;
  content?: string;
}): Promise<NotifyTestResult> {
  return postJson<NotifyTestResult>("/api/v1/notify/test", {
    channel: input.channel,
    ...(input.title ? { title: input.title } : {}),
    ...(input.content ? { content: input.content } : {}),
  });
}

// ---------------------------------------------------------------------------
// LLM 模型（llm-core）
// ---------------------------------------------------------------------------

export interface AgentModel {
  deployment_id: string;
  model: string;
  provider: string;
  source: string;
  api_base?: string | null;
  deployment_name?: string | null;
  is_primary?: boolean;
  is_fallback?: boolean;
}

export function fetchAgentModels(
  signal?: AbortSignal,
): Promise<{ models: AgentModel[] }> {
  return getJson<{ models: AgentModel[] }>("/api/v1/agent/models", signal);
}

// ---------------------------------------------------------------------------
// 旧数据导入（system config）
// ---------------------------------------------------------------------------

export type LegacyImportKind = "env" | "database" | "strategies" | "oauth";

export interface LegacyImportItem {
  kind: LegacyImportKind | string;
  path: string;
  found: boolean;
  summary: string;
  details?: string[];
}

export interface LegacyImportScan {
  source_path: string;
  exists: boolean;
  items: LegacyImportItem[];
}

export interface LegacyImportValidateResult {
  valid: boolean;
  issues: string[];
  will_import: Record<string, unknown>;
}

export interface LegacyImportApplyResult {
  imported: Record<string, unknown>;
  skipped: string[];
  backup_path: string;
}

export function scanLegacyImport(
  path?: string,
  signal?: AbortSignal,
): Promise<LegacyImportScan> {
  const trimmed = path?.trim();
  return getJson<LegacyImportScan>(
    `/api/v1/system/config/legacy-import/scan${query({ path: trimmed })}`,
    signal,
  );
}

export function validateLegacyImport(input: {
  path?: string;
  kinds?: string[];
}): Promise<LegacyImportValidateResult> {
  const path = input.path?.trim();
  return postJson<LegacyImportValidateResult>(
    "/api/v1/system/config/legacy-import/validate",
    {
      ...(path ? { path } : {}),
      ...(input.kinds && input.kinds.length ? { kinds: input.kinds } : {}),
    },
  );
}

export function applyLegacyImport(input: {
  path?: string;
  kinds?: string[];
  confirm: true;
}): Promise<LegacyImportApplyResult> {
  const path = input.path?.trim();
  return postJson<LegacyImportApplyResult>(
    "/api/v1/system/config/legacy-import/apply",
    {
      ...(path ? { path } : {}),
      ...(input.kinds && input.kinds.length ? { kinds: input.kinds } : {}),
      confirm: true,
    },
  );
}

// ---------------------------------------------------------------------------
// 系统配置与运维
// ---------------------------------------------------------------------------

export interface ConfigItem {
  key: string;
  value: unknown;
  is_masked?: boolean;
  raw_value_exists?: boolean;
}

export interface ConfigSchemaField {
  key: string;
  type: string;
  required?: boolean;
  secret?: boolean;
  default?: unknown;
  description?: string;
}

export interface SystemConfigResponse {
  config_version: string;
  items: ConfigItem[];
  values?: Record<string, unknown>;
  schema?: { fields: ConfigSchemaField[] };
}

export interface ConfigIssue {
  key: string;
  message: string;
}

export interface SystemConfigValidateResult {
  valid: boolean;
  issues: ConfigIssue[];
}

export interface SystemConfigUpdateResult {
  config_version: string;
  updated_count: number;
  reloaded: boolean;
  config?: { config_version: string; items: ConfigItem[] };
}

export interface SystemConfigExport {
  config_version: string;
  content: string;
  exported_at: string;
}

export interface SystemConfigImportResult {
  config_version: string;
  imported_count: number;
  reloaded: boolean;
}

export function fetchSystemConfig(signal?: AbortSignal): Promise<SystemConfigResponse> {
  return getJson<SystemConfigResponse>("/api/v1/system/config", signal);
}

export function fetchSystemConfigSchema(signal?: AbortSignal): Promise<{ version: string; fields: ConfigSchemaField[] }> {
  return getJson<{ version: string; fields: ConfigSchemaField[] }>("/api/v1/system/config/schema", signal);
}

export function validateSystemConfig(items: ConfigItem[]): Promise<SystemConfigValidateResult> {
  return postJson<SystemConfigValidateResult>("/api/v1/system/config/validate", { items });
}

export function updateSystemConfig(input: {
  config_version?: string;
  items: ConfigItem[];
}): Promise<SystemConfigUpdateResult> {
  return request<SystemConfigUpdateResult>("/api/v1/system/config", {
    method: "PUT",
    body: { ...input, reload_now: true },
  });
}

export function exportSystemConfig(signal?: AbortSignal): Promise<SystemConfigExport> {
  return getJson<SystemConfigExport>("/api/v1/system/config/export", signal);
}

export function importSystemConfig(input: {
  content: string;
  config_version?: string;
}): Promise<SystemConfigImportResult> {
  return postJson<SystemConfigImportResult>("/api/v1/system/config/import", {
    ...input,
    reload_now: true,
  });
}

export interface DoctorCheck {
  id: string;
  status: string;
  message: string;
}

export interface SystemDoctor {
  generated_at: string;
  ok: boolean;
  config?: { config_version: string; item_count: number; secret_count: number };
  llm?: { available?: boolean; message?: string };
  storage?: { path?: string; migrations_applied?: number; integrity_ok?: boolean };
  checks: DoctorCheck[];
}

export interface SchedulerStatus {
  running: boolean;
  enabled: boolean;
  scheduler?: string;
  interval_minutes?: number;
  last_run_at?: string | null;
  last_finished_at?: string | null;
  next_run_at?: string | null;
  last_error?: string | null;
  stats?: Record<string, unknown> | null;
}

export interface SchedulerRunResult {
  accepted?: boolean;
  task_id?: string;
  started_at?: string;
  finished_at?: string;
  message?: string;
  stats?: Record<string, unknown> | null;
  error?: string | null;
  running?: boolean;
}

export function fetchSystemDoctor(signal?: AbortSignal): Promise<SystemDoctor> {
  return getJson<SystemDoctor>("/api/v1/system/doctor", signal);
}

export function fetchSchedulerStatus(signal?: AbortSignal): Promise<SchedulerStatus> {
  return getJson<SchedulerStatus>("/api/v1/system/scheduler/status", signal);
}

export function runSchedulerNow(): Promise<SchedulerRunResult> {
  return postJson<SchedulerRunResult>("/api/v1/system/scheduler/run-now");
}

// ---------------------------------------------------------------------------
// 数据概览、情报与市场情绪
// ---------------------------------------------------------------------------

export interface DataOverview {
  generated_at?: string;
  capability_symbol?: string;
  providers?: { id: string; enabled: boolean; healthy: boolean; latency_ms?: number | null; last_error?: string | null; realtime_quote?: boolean; daily_history?: boolean }[];
  provider_order?: string[];
  cache?: { hits: number; misses: number };
  datasets?: { name: string; rows: number; from_date?: string | null; to_date?: string | null }[];
  capabilities?: Record<string, boolean>;
}

export function fetchDataOverview(signal?: AbortSignal): Promise<DataOverview> {
  return getJson<DataOverview>("/api/v1/data/overview", signal);
}

export function fetchDataCapabilities(signal?: AbortSignal): Promise<DataOverview> {
  return getJson<DataOverview>("/api/v1/data/capabilities", signal);
}

export interface IntelligenceSource {
  id: number;
  name: string;
  source_type: string;
  url: string;
  enabled: boolean;
  scope_type: string;
  scope_value?: string | null;
  market: string;
  description?: string | null;
  last_status?: string | null;
  last_error?: string | null;
  last_fetched_at?: string | null;
}

export interface IntelligenceSourceInput {
  name: string;
  url: string;
  source_type: string;
  enabled?: boolean;
  scope_type?: string;
  scope_value?: string | null;
  market?: string;
  description?: string | null;
  query?: string | null;
}

export interface IntelligenceItem {
  id: number;
  source_id?: number | null;
  source_name?: string | null;
  source_type: string;
  title: string;
  summary?: string | null;
  url: string;
  source?: string | null;
  published_at?: string | null;
  scope_type?: string;
  scope_value?: string | null;
  market?: string;
  fetched_at?: string | null;
}

export interface IntelligenceTestResult {
  ok: boolean;
  fetched_count: number;
  sample_items?: { title?: string; url?: string; published_at?: string | null }[];
}

export interface IntelligenceFetchResult {
  source_id?: number;
  fetched_count?: number;
  inserted_count?: number;
  skipped_count?: number;
  status?: string;
  message?: string;
}

export interface IntelligenceSearchResult {
  query: string;
  provider: string;
  count: number;
  results: { title: string; url: string; snippet?: string; source?: string; provider?: string; published_at?: string | null }[];
}

export function fetchIntelligenceSources(params: { page?: number; page_size?: number } = {}, signal?: AbortSignal): Promise<{ items: IntelligenceSource[]; total: number }> {
  return getJson<{ items: IntelligenceSource[]; total: number }>(`/api/v1/intelligence/sources${query(params)}`, signal);
}

export function createIntelligenceSource(input: IntelligenceSourceInput): Promise<IntelligenceSource> {
  return postJson<IntelligenceSource>("/api/v1/intelligence/sources", input);
}

export function testIntelligenceSource(input: IntelligenceSourceInput): Promise<IntelligenceTestResult> {
  return postJson<IntelligenceTestResult>("/api/v1/intelligence/sources/test", input);
}

export function fetchIntelligenceSource(sourceId: number): Promise<IntelligenceFetchResult> {
  return postJson<IntelligenceFetchResult>(`/api/v1/intelligence/sources/${sourceId}/fetch`);
}

export function fetchIntelligenceItems(params: { page?: number; page_size?: number; query?: string } = {}, signal?: AbortSignal): Promise<{ items: IntelligenceItem[]; total: number }> {
  return getJson<{ items: IntelligenceItem[]; total: number }>(`/api/v1/intelligence/items${query(params)}`, signal);
}

export function searchIntelligence(q: string, signal?: AbortSignal): Promise<IntelligenceSearchResult> {
  return getJson<IntelligenceSearchResult>(`/api/v1/intelligence/search${query({ q })}`, signal);
}

export interface SentimentSnapshot {
  market?: string;
  trade_date: string;
  created_at?: string;
  quality_status?: string;
  metrics?: Record<string, unknown>;
  narrative?: {
    analysis?: string | null;
    next_day_watch?: string | null;
    risk_notes?: string | null;
  } | null;
}

export interface SentimentTrend {
  end_date: string;
  window_sessions?: number;
  session_dates?: string[];
  missing_dates?: string[];
  items: SentimentSnapshot[];
}

export interface SentimentNarrativeResult {
  trade_date?: string;
  narrative?: { analysis?: string | null; next_day_watch?: string | null; risk_notes?: string | null; model?: string | null };
  fields?: { analysis?: string | null; next_day_watch?: string | null; risk_notes?: string | null };
  persisted?: boolean;
}

export function fetchMarketSentimentSnapshots(params: { end_date?: string; limit?: number } = {}, signal?: AbortSignal): Promise<{ items: SentimentSnapshot[] }> {
  return getJson<{ items: SentimentSnapshot[] }>(`/api/v1/market-sentiment/snapshots${query(params)}`, signal);
}

export function fetchMarketSentimentTrend(params: { end_date: string; limit?: number }, signal?: AbortSignal): Promise<SentimentTrend> {
  return getJson<SentimentTrend>(`/api/v1/market-sentiment/trend${query(params)}`, signal);
}

export function createMarketSentimentNarrative(input: { trade_date: string; text?: string; persist?: boolean }): Promise<SentimentNarrativeResult> {
  return postJson<SentimentNarrativeResult>("/api/v1/market-sentiment/narratives", input);
}

// ---------------------------------------------------------------------------
// 分析任务、历史报告与市场复盘
// ---------------------------------------------------------------------------

export interface AnalysisTask {
  task_id?: string;
  id?: string;
  kind?: string;
  task_type?: string;
  status?: string;
  progress?: number;
  message?: string | null;
  error?: string | null;
  created_at?: string | null;
  updated_at?: string | null;
  record_id?: string | null;
  results?: unknown[];
}

export interface AnalysisTaskStatus {
  task_id: string;
  trace_id?: string;
  kind?: string;
  task_type?: string;
  status: string;
  progress?: number;
  message?: string | null;
  error?: string | null;
  record_id?: string | null;
  result?: unknown;
  flow?: { step?: string; status?: string; [key: string]: unknown }[];
}

export interface AnalysisTaskFlow {
  task_id: string;
  status?: string;
  steps?: { step?: string; status?: string; [key: string]: unknown }[];
  flow?: { step?: string; status?: string; [key: string]: unknown }[];
}

export interface AnalysisReport {
  [key: string]: unknown;
}

export function fetchAnalysisTasks(params: { limit?: number; status?: string } = {}, signal?: AbortSignal): Promise<{ tasks: AnalysisTask[]; items?: AnalysisTask[]; total?: number }> {
  return getJson<{ tasks: AnalysisTask[]; items?: AnalysisTask[]; total?: number }>(`/api/v1/analysis/tasks${query(params)}`, signal);
}

export function fetchAnalysisTaskStatus(taskId: string, signal?: AbortSignal): Promise<AnalysisTaskStatus> {
  return getJson<AnalysisTaskStatus>(`/api/v1/analysis/status/${encodeURIComponent(taskId)}`, signal);
}

export function fetchAnalysisTaskFlow(taskId: string, signal?: AbortSignal): Promise<AnalysisTaskFlow> {
  return getJson<AnalysisTaskFlow>(`/api/v1/analysis/tasks/${encodeURIComponent(taskId)}/flow`, signal);
}

export function fetchAnalysisReport(recordId: string, signal?: AbortSignal): Promise<AnalysisReport> {
  return getJson<AnalysisReport>(`/api/v1/history/${encodeURIComponent(recordId)}`, signal);
}

export function fetchAnalysisReportMarkdown(recordId: string, signal?: AbortSignal): Promise<{ content: string }> {
  return getJson<{ content: string }>(`/api/v1/history/${encodeURIComponent(recordId)}/markdown`, signal);
}

export function triggerMarketReview(input: { region?: string; trade_date?: string; language?: string } = {}): Promise<AnalysisTaskStatus & { task_id: string }> {
  return postJson<AnalysisTaskStatus & { task_id: string }>("/api/v1/analysis/market-review", input);
}

// ---------------------------------------------------------------------------
// Agent 技能与深度研究
// ---------------------------------------------------------------------------

export interface AgentSkill {
  id: string;
  name: string;
  description?: string;
  category?: string;
  version?: string;
}

export interface AgentResearchResult {
  success: boolean;
  content: string;
  sources?: unknown[];
  token_usage?: number;
  error?: string | null;
}

export function fetchAgentSkills(signal?: AbortSignal): Promise<{ skills: AgentSkill[]; default_skill_id?: string }> {
  return getJson<{ skills: AgentSkill[]; default_skill_id?: string }>("/api/v1/agent/skills", signal);
}

export function researchAgent(input: { question: string; stock_code?: string }): Promise<AgentResearchResult> {
  const stockCode = input.stock_code?.trim();
  return postJson<AgentResearchResult>("/api/v1/agent/research", {
    question: input.question,
    ...(stockCode ? { stock_code: stockCode } : {}),
  });
}

// ---------------------------------------------------------------------------
// 持仓汇率刷新、持仓分析与账户管理
// ---------------------------------------------------------------------------

export interface FxRefreshPair {
  from_currency: string;
  to_currency: string;
  status: "updated" | "updated_stale" | "unsupported" | "failed" | "disabled";
  error: string | null;
  rate: {
    from_currency: string;
    to_currency: string;
    rate: number;
    rate_date: string;
    source: string;
    updated_at: string;
  } | null;
}

export interface FxRefreshResult {
  as_of: string;
  account_count: number;
  refresh_enabled: boolean;
  disabled_reason?: string | null;
  pair_count: number;
  updated_count: number;
  stale_count: number;
  error_count: number;
  pairs: FxRefreshPair[];
}

export interface PositionAnalysisResult {
  task_id: string;
  trace_id?: string;
  status: string;
  message: string;
  analysis_phase?: string;
}

export function refreshPortfolioFx(params: { account_id?: number; as_of?: string } = {}): Promise<FxRefreshResult> {
  return postJson<FxRefreshResult>(`/api/v1/portfolio/fx/refresh${query(params)}`);
}

export function analyzePortfolioPosition(symbol: string, input: { account_id?: number; analysis_phase?: string; force?: boolean } = {}): Promise<PositionAnalysisResult> {
  return postJson<PositionAnalysisResult>(`/api/v1/portfolio/positions/${encodeURIComponent(symbol)}/analysis`, input);
}

export function updatePortfolioAccount(accountId: number, patch: {
  name?: string;
  broker?: string;
  market?: string;
  base_currency?: string;
  owner_id?: string;
  is_active?: boolean;
}): Promise<PortfolioAccount> {
  return request<PortfolioAccount>(`/api/v1/portfolio/accounts/${accountId}`, { method: "PUT", body: patch });
}

export function deletePortfolioAccount(accountId: number): Promise<{ deleted: number }> {
  return deleteJson<{ deleted: number }>(`/api/v1/portfolio/accounts/${accountId}`);
}

// ---------------------------------------------------------------------------
// 选股状态、热点与运行后续动作
// ---------------------------------------------------------------------------

export interface ScreeningStatusInfo {
  enabled: boolean;
  available: boolean;
  engine?: string;
  contract_version?: string;
  version?: string;
  strategy_count?: number;
  supported_markets?: string[];
  runs_persisted?: number;
}

export interface ScreeningHotspots {
  enabled?: boolean;
  provider?: string;
  provider_used?: string;
  hotspot_count?: number;
  hotspots?: Record<string, unknown>[];
  message?: string;
}

export interface ScreeningPromoteResult {
  run_id: string;
  top_n?: number;
  added_count: number;
  skipped_count?: number;
  added?: { code: string; name?: string }[];
  skipped?: { code: string; reason?: string }[];
  watchlist_count?: number;
}

export interface ScreeningAnalyzeTopResult {
  run_id: string;
  top_n?: number;
  report_type?: string;
  requested?: number;
  analyzed?: { code: string; name?: string; task_id?: string; status?: string }[];
  message?: string;
}

export function fetchScreeningStatus(signal?: AbortSignal): Promise<ScreeningStatusInfo> {
  return getJson<ScreeningStatusInfo>("/api/v1/screening/status", signal);
}

export function fetchScreeningHotspots(params: { provider?: string; top?: number } = {}, signal?: AbortSignal): Promise<ScreeningHotspots> {
  return getJson<ScreeningHotspots>(`/api/v1/screening/hotspots${query(params)}`, signal);
}

export function promoteScreeningRun(runId: string, input: { top_n?: number } = {}): Promise<ScreeningPromoteResult> {
  return postJson<ScreeningPromoteResult>(`/api/v1/screening/runs/${encodeURIComponent(runId)}/promote-watchlist`, input);
}

export function analyzeScreeningTop(runId: string, input: { top_n?: number; report_type?: string } = {}): Promise<ScreeningAnalyzeTopResult> {
  return postJson<ScreeningAnalyzeTopResult>(`/api/v1/screening/runs/${encodeURIComponent(runId)}/analyze-top`, input);
}

// ---------------------------------------------------------------------------
// 错误工具
// ---------------------------------------------------------------------------

export function isServiceUnavailable(error: unknown): boolean {
  return error instanceof ApiError && (error.status === 503 || error.code === "service_unavailable");
}

const ERROR_TEXT_MAP: { pattern: RegExp; text: string }[] = [
  { pattern: /password must be at least 6 characters/i, text: "密码至少 6 位" },
  { pattern: /passwords? do not match|password mismatch/i, text: "两次输入的密码不一致" },
  { pattern: /invalid credentials/i, text: "账号或密码错误" },
  { pattern: /invalid stock code/i, text: "股票代码格式无效，请输入如 600519 的代码" },
  { pattern: /name must not contain whitespace/i, text: "策略名称不能包含空白字符" },
  { pattern: /strategy name '([^']*)' does not match requested name '([^']*)'/i, text: "策略 YAML 中的 name 与填写的策略名称不一致" },
  { pattern: /no configured llm provider/i, text: "未配置可用的 LLM provider（请设置 OPENAI_API_KEY、OPENAI_BASE_URL）" },
  { pattern: /no llm provider configured/i, text: "未配置可用的 LLM provider（请设置 OPENAI_API_KEY、OPENAI_BASE_URL）" },
  { pattern: /not authenticated|unauthorized/i, text: "登录已失效，请重新登录" },
  { pattern: /forbidden/i, text: "没有权限执行此操作" },
];

function translateErrorText(raw: string): string | null {
  if (/[\u4e00-\u9fff]/.test(raw)) return null;
  const yaml = raw.match(/invalid yaml:\s*(.*)/i);
  if (yaml) return `策略 YAML 格式无效：${yaml[1]}`;
  for (const entry of ERROR_TEXT_MAP) {
    if (entry.pattern.test(raw)) return entry.text;
  }
  return null;
}

export function isNetworkFailure(error: unknown): boolean {
  if (!error) return false;
  if (error instanceof ApiError) {
    return error.status === 502 || error.status === 504 || error.code === "proxy_error";
  }
  const name = error instanceof Error ? error.name : "";
  if (name === "AbortError") return false;
  const raw =
    error instanceof Error
      ? error.message
      : typeof error === "string"
        ? error
        : "";
  if (/abort|cancelled|canceled/i.test(raw)) return false;
  if (error instanceof TypeError) return true;
  return /network request failed|failed to fetch|fetch failed|networkerror|load failed|err_connection|econnrefused|enotfound|connection refused|network unavailable/i.test(raw);
}

export function errorMessage(error: unknown, detail?: unknown): string {
  if (isNetworkFailure(error)) {
    console.error("[api] network failure:", detail ?? error);
    return `无法连接到服务端 ${serverAddressLabel()}`;
  }
  const raw =
    error instanceof ApiError
      ? error.message
      : error instanceof Error
        ? error.message
        : typeof error === "string"
          ? error
          : "";
  if (raw) {
    const mapped = translateErrorText(raw);
    if (mapped) return mapped;
    if (/[\u4e00-\u9fff]/.test(raw)) return raw;
  }
  if (error instanceof Error && error.name === "AbortError") return "已取消";
  console.error("[api] raw error:", detail ?? error);
  return "操作失败，请稍后重试";
}
