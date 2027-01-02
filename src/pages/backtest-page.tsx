import { Scroll, Text, View, effect, resource, signal } from "nsh";
import { navigateQuery, routeUrl } from "../router";
import { decodeBacktestQuery, encodeBacktestQuery, validFilterDate } from "../route-query";
import { Icon } from "nsh-icon";
import {
  Activity,
  ChartColumn,
  ChevronDown,
  ChevronLeft,
  ChevronRight,
  ChevronUp,
  History,
  Play,
  RefreshCw,
  ShieldAlert,
  Target,
  TrendingUp,
} from "nsh-icon-lucide";
import {
  Alert,
  AlertDescription,
  AlertTitle,
  Badge,
  Field,
  FieldDescription,
  FieldError,
  FieldLabel,
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
  Tabs,
  TabsContent,
  TabsList,
  toast,
  type BadgeVariant,
  type SelectItem,} from "nsh-ui";
import { Button, Input, NumberInput, Select, Switch, TabsTrigger } from "../components/ui";
import {
  ApiError,
  errorMessage,
  fetchBacktestPerformance,
  fetchBacktestResults,
  fetchBacktestStockPerformance,
  fetchBacktestStrategies,
  fetchHistory,
  isServiceUnavailable,
  runBacktest,
  runParameterizedBacktest,
  type BacktestResultItem,
  type BacktestRunStats,
  type BacktestStrategy,
  type BacktestSummary,
  type ParameterizedBar,
  type ParameterizedResult,
  type ParameterizedTrade,
} from "../api";
import {
  DisabledAlert,
  EmptyState,
  ErrorAlert,
  LoadingCard,
  MetricCell,
  PageHeader,
  SectionHeading,
  SignedNumber,
  StatTile,
} from "../components";
import { actionLabel, fmtAmount, fmtDateTime, fmtPrice, fmtSigned } from "../format";

const PAGE_SIZE = 20;

const STRATEGY_FALLBACK: Record<string, string> = {
  ma_cross: "均线交叉",
  buy_and_hold: "买入持有",
  rsi_reversion: "RSI 均值回归",
};

const EVAL_WINDOW_ITEMS: SelectItem[] = [
  { value: "", title: "全部窗口" },
  { value: "5", title: "5 个交易日" },
  { value: "10", title: "10 个交易日" },
  { value: "20", title: "20 个交易日" },
  { value: "30", title: "30 个交易日" },
];

const OUTCOME_LABEL: Record<string, string> = {
  win: "盈利",
  loss: "亏损",
  neutral: "中性",
};

const OUTCOME_TONE: Record<string, BadgeVariant> = {
  win: "success",
  loss: "destructive",
  neutral: "warning",
};

const EVAL_STATUS_LABEL: Record<string, string> = {
  completed: "已完成",
  insufficient: "数据不足",
  pending: "待评估",
};

const MOVEMENT_LABEL: Record<string, string> = {
  up: "上涨",
  down: "下跌",
  flat: "震荡",
  neutral: "震荡",
};

const DIRECTION_LABEL: Record<string, string> = {
  up: "看涨",
  down: "看跌",
  flat: "震荡",
  neutral: "中性",
};

const EXIT_REASON_LABEL: Record<string, string> = {
  stop_loss: "止损离场",
  take_profit: "止盈离场",
  window_end: "窗口结束",
  signal: "信号反转",
  end_of_window: "窗口结束",
};

const HIT_LABEL: Record<string, string> = {
  true: "已触发",
  false: "未触发",
};

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

function fmtRatio(value: number | null | undefined): string {
  if (value === null || value === undefined || !Number.isFinite(value)) return "—";
  return value.toFixed(2);
}

function fmtRate(value: number | null | undefined): string {
  if (value === null || value === undefined || !Number.isFinite(value)) return "—";
  return `${value.toFixed(2)}%`;
}

const ASSUMPTION_KEY_LABEL: Record<string, string> = {
  execution: "执行时机",
  commission_bps: "手续费",
  slippage_bps: "滑点",
  position_pct: "仓位",
  benchmark: "基准",
  risk_free_rate_pct: "无风险利率",
  initial_cash: "初始资金",
  execution_price: "成交价格",
  corporate_actions: "公司行为",
};

const ASSUMPTION_VALUE_LABEL: Record<string, string> = {
  next_open: "次日开盘",
  same_close: "当日收盘",
  open: "开盘价",
  close: "收盘价",
  buy_and_hold_same_symbol: "买入持有",
  buy_and_hold: "买入持有",
  equal_weight: "等权",
  adjusted_or_unadjusted_eod_as_supplied: "按所提供复权/未复权日线",
  adjusted: "复权日线",
  unadjusted: "未复权日线",
};

const RAW_ENUM_RE = /^[a-z][a-z0-9_]*$/i;

function assumptionLabel(key: string): string {
  return ASSUMPTION_KEY_LABEL[key] ?? "其他参数";
}

function assumptionValue(key: string, value: string): string {
  const raw = value.trim();
  if (ASSUMPTION_VALUE_LABEL[raw]) return ASSUMPTION_VALUE_LABEL[raw];
  const numeric = Number(raw);
  if (Number.isFinite(numeric)) {
    if (key === "position_pct") return `${(numeric * 100).toFixed(0)}%`;
    if (key.endsWith("_bps")) return `${numeric.toFixed(2)} bps`;
    if (key === "risk_free_rate_pct") return `${numeric.toFixed(2)}%`;
    if (key === "initial_cash") return `¥${numeric.toLocaleString("zh-CN", { minimumFractionDigits: 2, maximumFractionDigits: 2 })}`;
  }
  // Never leak an untranslated backend enum token to the UI.
  return RAW_ENUM_RE.test(raw) ? "其他" : raw;
}

function fmtSignedYuan(value: number): string {
  return fmtSigned(value);
}

function downsample<T>(items: T[], limit: number): T[] {
  if (items.length <= limit) return items;
  const step = (items.length - 1) / (limit - 1);
  const out: T[] = [];
  for (let i = 0; i < limit; i += 1) out.push(items[Math.round(i * step)]);
  return out;
}

function outcomeTone(outcome: string | null): BadgeVariant {
  return OUTCOME_TONE[outcome ?? ""] ?? "secondary";
}

function outcomeText(outcome: string | null): string {
  return OUTCOME_LABEL[outcome ?? ""] ?? (outcome || "待评估");
}

function evalStatusText(status: string): string {
  return EVAL_STATUS_LABEL[status] ?? status;
}

function hitText(value: boolean | null): string {
  if (value === null) return "—";
  return HIT_LABEL[String(value)] ?? "—";
}

function isNotFound(error: unknown): boolean {
  return error instanceof ApiError && error.status === 404;
}

// ---------------------------------------------------------------------------
// Equity curve and drawdown
// ---------------------------------------------------------------------------

function EquityChart(props: { curve: ParameterizedResult["equity_curve"] }) {
  const points = () => downsample(props.curve, 72);
  const range = () => {
    let min = Number.POSITIVE_INFINITY;
    let max = Number.NEGATIVE_INFINITY;
    for (const point of props.curve) {
      min = Math.min(min, point.equity, point.benchmark);
      max = Math.max(max, point.equity, point.benchmark);
    }
    if (!Number.isFinite(min) || !Number.isFinite(max)) return { min: 0, max: 1 };
    return max > min ? { min, max } : { min, max: min + 1 };
  };
  const heightPct = (value: number): `${number}%` => {
    const bounds = range();
    return `${8 + ((value - bounds.min) / (bounds.max - bounds.min)) * 92}%` as `${number}%`;
  };
  const maxDrawdown = () => {
    let max = 0;
    for (const point of props.curve) max = Math.max(max, point.drawdown_pct);
    return max > 0 ? max : 1;
  };
  const drawdownPct = (value: number): `${number}%` =>
    `${Math.max(3, (value / maxDrawdown()) * 100)}%` as `${number}%`;
  return (
    <View class="gap-3">
      <View class="gap-2 rounded-(--radius-md) border border-border bg-card p-3">
        <View class="flex-row flex-wrap items-center justify-between gap-2">
          <Text class="text-sm font-medium text-foreground">净值曲线</Text>
          <View class="flex-row flex-wrap items-center gap-3">
            <View class="flex-row items-center gap-1.5">
              <View class="size-2 rounded-full bg-primary" />
              <Text class="text-xs text-muted-foreground">策略净值</Text>
            </View>
            <View class="flex-row items-center gap-1.5">
              <View class="size-2 rounded-full bg-muted-foreground" />
              <Text class="text-xs text-muted-foreground">基准（买入持有）</Text>
            </View>
          </View>
        </View>
        <View class="h-[140px] flex-row items-end gap-[2px]">
          <Each of={points()} key={(point) => point.date}>
            {(point) => (
              <View class="h-full min-w-[2px] flex-1 flex-row items-end gap-[1px]">
                <View class="w-1/2 rounded-t-(--radius-xs) bg-primary" style={{ height: heightPct(point().equity) }} />
                <View class="w-1/2 rounded-t-(--radius-xs) bg-muted-foreground/60" style={{ height: heightPct(point().benchmark) }} />
              </View>
            )}
          </Each>
        </View>
        <View class="flex-row flex-wrap items-center justify-between gap-2">
          <Text class="font-mono text-xs text-muted-foreground">{props.curve[0]?.date ?? "—"}</Text>
          <Text class="text-xs text-muted-foreground">按收盘价逐日盯市，已扣除手续费与滑点</Text>
          <Text class="font-mono text-xs text-muted-foreground">{props.curve[props.curve.length - 1]?.date ?? "—"}</Text>
        </View>
      </View>

      <View class="gap-2 rounded-(--radius-md) border border-border bg-card p-3">
        <View class="flex-row flex-wrap items-center justify-between gap-2">
          <Text class="text-sm font-medium text-foreground">回撤曲线</Text>
          <Text class="font-mono text-xs text-destructive">最大回撤 {maxDrawdown().toFixed(2)}%</Text>
        </View>
        <View class="h-[56px] flex-row items-start gap-[2px]">
          <Each of={points()} key={(point) => point.date}>
            {(point) => (
              <View class="h-full min-w-[2px] flex-1 justify-start">
                <View class="w-full rounded-b-(--radius-xs) bg-destructive/70" style={{ height: drawdownPct(point().drawdown_pct) }} />
              </View>
            )}
          </Each>
        </View>
      </View>
    </View>
  );
}

// ---------------------------------------------------------------------------
// Parameterized result panel
// ---------------------------------------------------------------------------

function strategyName(id: string, strategies: BacktestStrategy[]): string {
  return strategies.find((item) => item.id === id)?.label ?? STRATEGY_FALLBACK[id] ?? id;
}

function ParameterizedResultPanel(props: { result: ParameterizedResult; strategies: BacktestStrategy[] }) {
  const result = () => props.result;
  const months = () => {
    const entries = Object.entries(result().monthly_returns);
    return entries
      .map((pair) => ({ month: pair[0], value: pair[1] }))
      .sort((a, b) => (a.month < b.month ? -1 : a.month > b.month ? 1 : 0));
  };
  const trades = () => result().trades;
  return (
    <View class="gap-4">
      <SectionHeading
        title="回测结果"
        meta={`${result().symbol || "—"} · ${strategyName(result().strategy, props.strategies)} · ${result().start_date ?? "—"} → ${result().end_date ?? "—"}`}
      />

      <View class="grid grid-cols-2 gap-3 md:grid-cols-3 xl:grid-cols-5">
        <StatTile
          label="总收益"
          signed={result().total_return_pct}
          percent={true}
          hint={`期末权益 ${fmtAmount(result().final_equity)}`}
          icon={TrendingUp}
        />
        <StatTile
          label="年化收益"
          signed={result().annualized_return_pct}
          percent={true}
          hint={`初始资金 ${fmtAmount(result().initial_cash)}`}
          icon={Activity}
        />
        <StatTile
          label="基准收益"
          signed={result().benchmark_return_pct}
          percent={true}
          hint="买入持有"
          icon={ChartColumn}
        />
        <StatTile
          label="超额收益"
          signed={result().excess_return_pct}
          percent={true}
          hint="相对基准"
          icon={Target}
        />
        <StatTile
          label="最大回撤"
          value={`${result().max_drawdown_pct.toFixed(2)}%`}
          hint={`波动率 ${result().volatility_pct.toFixed(2)}%`}
          icon={ShieldAlert}
          tone="warning"
        />
        <StatTile label="夏普比率" value={fmtRatio(result().sharpe_ratio)} hint={`Sortino ${fmtRatio(result().sortino_ratio)}`} icon={Activity} />
        <StatTile label="卡玛比率" value={fmtRatio(result().calmar_ratio)} hint={`无风险 ${result().params.risk_free_rate_pct}%`} icon={Activity} />
        <StatTile
          label="胜率"
          value={fmtRate(result().win_rate_pct)}
          hint={`盈亏比 ${fmtRatio(result().profit_factor)}`}
          icon={Target}
        />
        <StatTile label="交易次数" value={String(result().trade_count)} hint={`仓位 ${(result().params.position_pct * 100).toFixed(0)}%`} icon={History} />
      </View>

      <If when={result().warnings.length > 0}>
        <Alert variant="warning" icon="info">
          <AlertTitle>回测提示</AlertTitle>
          <AlertDescription>{result().warnings.map((warning) => localizedBacktestWarning(warning)).join(" · ")}</AlertDescription>
        </Alert>
      </If>

      <EquityChart curve={result().equity_curve} />

      <SectionHeading title="月度表现" meta={`${months().length} 个月`} />
      <If when={months().length === 0}>
        <EmptyState icon={ChartColumn} title="暂无月度收益" description="回测区间不足一个完整月份时不会生成月度表现。" />
      </If>
      <If when={months().length > 0}>
        <View class="flex-row flex-wrap gap-2">
          <Each of={months()} key={(entry) => entry.month}>
            {(entry) => (
              <View class="w-[128px] flex-none gap-1 rounded-(--radius-md) border border-border bg-card px-3 py-2">
                <Text class="font-mono text-xs text-muted-foreground">{entry().month}</Text>
                <SignedNumber value={entry().value} percent={true} size="sm" />
              </View>
            )}
          </Each>
        </View>
      </If>

      <SectionHeading title="交易明细" meta={`${trades().length} 笔`} />
      <If when={trades().length === 0}>
        <EmptyState
          icon={History}
          title="该参数下没有产生交易"
          description="策略信号在回测窗口内未触发完整买卖，可调整均线周期或 RSI 阈值后重试。"
        />
      </If>
      <If when={trades().length > 0}>
        <View class="overflow-hidden rounded-(--radius-md) border border-border bg-card">
          <Scroll horizontal class="w-full" accessibilityLabel="回测交易横向滚动">
          <Table class="min-w-[844px]" size="sm" accessibilityLabel="回测交易明细">
            <TableHeader>
              <TableRow>
                <TableHead class="w-[104px] flex-none px-3">入场日</TableHead>
                <TableHead class="w-[104px] flex-none px-2">出场日</TableHead>
                <TableHead class="w-[88px] flex-none items-end px-2">买入价</TableHead>
                <TableHead class="w-[88px] flex-none items-end px-2">卖出价</TableHead>
                <TableHead class="w-[84px] flex-none items-end px-2">数量</TableHead>
                <TableHead class="w-[104px] flex-none items-end px-2">盈亏</TableHead>
                <TableHead class="w-[96px] flex-none items-end px-2">收益率</TableHead>
                <TableHead class="w-[72px] flex-none items-end px-2">持有</TableHead>
                <TableHead class="w-[104px] flex-none px-2">离场原因</TableHead>
              </TableRow>
            </TableHeader>
            <TableBody>
              <Each of={trades()} key={(trade) => `${trade.entry_date}-${trade.exit_date}`}>
                {(trade) => <TradeRow trade={trade()} />}
              </Each>
            </TableBody>
          </Table>
          </Scroll>
        </View>
      </If>

      <SectionHeading title="假设与基准" meta={`${result().assumptions.length} 条假设`} />
      <View class="gap-2 rounded-(--radius-md) border border-border bg-card p-3">
        <View class="flex-row flex-wrap items-center gap-2">
          <Badge variant="secondary" presentation="dot">基准：买入持有</Badge>
          <Text class="text-xs text-muted-foreground">首个交易日开盘买入并持有至窗口结束，同样扣除手续费与滑点。</Text>
        </View>
        <View class="flex-row flex-wrap gap-3">
          <Each of={result().assumptions} key={(item) => item.key}>
            {(item) => (
              <View class="min-w-[200px] flex-1 gap-0.5 rounded-(--radius-sm) bg-muted/40 px-3 py-2">
                <Text class="text-xs text-muted-foreground">{assumptionLabel(item().key)}</Text>
                <Text class="text-sm text-foreground">{assumptionValue(item().key, item().value)}</Text>
              </View>
            )}
          </Each>
        </View>
      </View>
    </View>
  );
}

function TradeRow(props: { trade: ParameterizedTrade }) {
  const trade = () => props.trade;
  return (
    <TableRow>
      <TableCell class="w-[104px] flex-none px-3">
        <Text class="font-mono text-xs text-muted-foreground">{trade().entry_date}</Text>
      </TableCell>
      <TableCell class="w-[104px] flex-none px-2">
        <Text class="font-mono text-xs text-muted-foreground">{trade().exit_date}</Text>
      </TableCell>
      <TableCell class="w-[88px] flex-none items-end px-2">
        <Text class="font-mono text-sm tabular-nums text-foreground">{fmtPrice(trade().entry_price)}</Text>
      </TableCell>
      <TableCell class="w-[88px] flex-none items-end px-2">
        <Text class="font-mono text-sm tabular-nums text-foreground">{fmtPrice(trade().exit_price)}</Text>
      </TableCell>
      <TableCell class="w-[84px] flex-none items-end px-2">
        <Text class="font-mono text-sm tabular-nums text-foreground">{fmtPrice(trade().quantity)}</Text>
      </TableCell>
      <TableCell class="w-[104px] flex-none items-end px-2">
        <Text
          class={`font-mono text-sm tabular-nums ${trade().pnl >= 0 ? "text-up" : "text-down"}`}
        >
          {fmtSignedYuan(trade().pnl)}
        </Text>
      </TableCell>
      <TableCell class="w-[96px] flex-none items-end px-2">
        <SignedNumber value={trade().return_pct} percent={true} size="sm" />
      </TableCell>
      <TableCell class="w-[72px] flex-none items-end px-2">
        <Text class="font-mono text-xs tabular-nums text-muted-foreground">{trade().holding_days} 日</Text>
      </TableCell>
      <TableCell class="w-[104px] flex-none px-2">
        <Badge variant={trade().exit_reason === "stop_loss" ? "destructive" : trade().exit_reason === "take_profit" ? "success" : "secondary"}>
          {EXIT_REASON_LABEL[trade().exit_reason] ?? trade().exit_reason}
        </Badge>
      </TableCell>
    </TableRow>
  );
}

// ---------------------------------------------------------------------------
// Parameterized tab
// ---------------------------------------------------------------------------

function ParameterizedTab(props: { strategies: BacktestStrategy[] }) {
  const code = signal("600519");
  const days = signal<number | null>(250);
  const bars = signal<ParameterizedBar[] | null>(null);
  const barsSummary = signal("");
  const barsError = signal("");
  const loadingBars = signal(false);

  const strategy = signal("ma_cross");
  const fastPeriod = signal<number | null>(5);
  const slowPeriod = signal<number | null>(20);
  const rsiPeriod = signal<number | null>(14);
  const rsiBuy = signal<number | null>(30);
  const rsiSell = signal<number | null>(70);
  const initialCash = signal<number | null>(100000);
  const commission = signal<number | null>(3);
  const slippage = signal<number | null>(2);
  const positionPct = signal<number | null>(100);
  const riskFree = signal<number | null>(2);

  const running = signal(false);
  const runError = signal("");
  const result = signal<ParameterizedResult | null>(null);

  const strategyItems = (): SelectItem[] =>
    props.strategies.map((item) => ({ value: item.id, title: item.label }));
  const activeStrategy = () => props.strategies.find((item) => item.id === strategy()) ?? null;

  const loadBars = async (): Promise<ParameterizedBar[]> => {
    const symbol = code().trim().toUpperCase();
    if (!symbol) throw new Error("请输入股票代码");
    const windowDays = days() ?? 250;
    if (windowDays < 30 || windowDays > 2000) throw new Error("历史天数需在 30 到 2000 之间");
    loadingBars.set(true);
    barsError.set("");
    try {
      const history = await fetchHistory(symbol, windowDays);
      const mapped: ParameterizedBar[] = history.data.map((bar) => ({
        date: bar.date,
        open: bar.open,
        high: bar.high,
        low: bar.low,
        close: bar.close,
        volume: bar.volume,
      }));
      if (mapped.length < 2) throw new Error("历史行情不足 2 根，无法回测");
      bars.set(mapped);
      barsSummary.set(
        `${history.stock_name ?? symbol} · ${mapped.length} 根日线 · ${mapped[0].date} → ${mapped[mapped.length - 1].date}`,
      );
      toast(`已载入 ${mapped.length} 根日线`, { kind: "success" });
      return mapped;
    } catch (err) {
      barsError.set(errorMessage(err));
      bars.set(null);
      barsSummary.set("");
      throw err;
    } finally {
      loadingBars.set(false);
    }
  };

  const validate = (): string | null => {
    if (!code().trim()) return "请输入股票代码";
    if (strategy() === "ma_cross") {
      const fast = fastPeriod();
      const slow = slowPeriod();
      if (fast === null || slow === null || fast <= 0 || slow <= 0) return "均线周期必须为正整数";
      if (fast >= slow) return "快速均线周期必须小于慢速均线周期";
    }
    if (strategy() === "rsi_reversion") {
      const period = rsiPeriod();
      const buy = rsiBuy();
      const sell = rsiSell();
      if (period === null || period < 2) return "RSI 周期至少为 2";
      if (buy === null || sell === null || buy < 0 || sell > 100 || buy >= sell) {
        return "RSI 阈值需满足 0 ≤ 买入 < 卖出 ≤ 100";
      }
    }
    if (initialCash() === null || initialCash()! <= 0) return "初始资金必须大于 0";
    if (commission() === null || commission()! < 0 || commission()! > 1000) return "手续费率需在 0 到 1000 bps 之间";
    if (slippage() === null || slippage()! < 0 || slippage()! > 1000) return "滑点需在 0 到 1000 bps 之间";
    if (positionPct() === null || positionPct()! <= 0 || positionPct()! > 100) return "仓位比例需在 1% 到 100% 之间";
    if (riskFree() === null || riskFree()! < 0) return "无风险利率不能为负";
    return null;
  };

  const run = async () => {
    if (running()) return;
    runError.set("");
    const problem = validate();
    if (problem) {
      runError.set(problem);
      return;
    }
    running.set(true);
    try {
      let data = bars();
      if (!data) data = await loadBars();
      const response = await runParameterizedBacktest({
        bars: data,
        params: {
          strategy: strategy(),
          fast_period: fastPeriod() ?? 5,
          slow_period: slowPeriod() ?? 20,
          rsi_period: rsiPeriod() ?? 14,
          rsi_buy_below: rsiBuy() ?? 30,
          rsi_sell_above: rsiSell() ?? 70,
          initial_cash: initialCash() ?? 100000,
          commission_bps: commission() ?? 0,
          slippage_bps: slippage() ?? 0,
          position_pct: (positionPct() ?? 100) / 100,
          risk_free_rate_pct: riskFree() ?? 0,
          symbol: code().trim().toUpperCase(),
        },
      });
      result.set(response);
      toast(`回测完成：总收益 ${response.total_return_pct >= 0 ? "+" : ""}${response.total_return_pct.toFixed(2)}%`, {
        kind: "success",
      });
    } catch (err) {
      runError.set(errorMessage(err));
    } finally {
      running.set(false);
    }
  };

  const onStrategy = (value: string | null) => {
    if (value) strategy.set(value);
    runError.set("");
  };

  return (
    <View class="gap-4">
      <View class="gap-3 rounded-(--radius-md) border border-border bg-card p-3">
        <View class="flex-row flex-wrap items-end gap-3">
          <Field class="w-[180px] flex-none">
            <FieldLabel><Text>股票代码</Text></FieldLabel>
            <Input
              value={code()}
              onChange={({ value }) => {
                code.set(value);
                bars.set(null);
                barsSummary.set("");
              }}
              placeholder="例如 600519"
              accessibilityLabel="回测股票代码"
            />
          </Field>
          <Field class="w-[132px] flex-none">
            <FieldLabel><Text>历史天数</Text></FieldLabel>
            <NumberInput
              value={days()}
              onChange={({ value }) => {
                days.set(value);
                bars.set(null);
                barsSummary.set("");
              }}
              min={30}
              max={2000}
              step={10}
              accessibilityLabel="历史天数"
            />
          </Field>
          <Field class="w-[200px] flex-none">
            <FieldLabel><Text>策略</Text></FieldLabel>
            <Select
              items={strategyItems()}
              value={strategy()}
              onChange={({ value }) => onStrategy(value)}
              accessibilityLabel="回测策略"
            />
          </Field>
          <View class="flex-row flex-wrap items-center gap-2">
            <Button
              variant="outline"
              onPress={() => {
                loadBars().catch(() => {});
              }}
              loading={loadingBars()}
              accessibilityLabel="获取行情"
            >
              <Icon icon={RefreshCw} size={16} class="text-current" />
              <Text class="text-sm text-current">获取行情</Text>
            </Button>
            <Button onPress={run} loading={running()} accessibilityLabel="运行参数回测">
              <Icon icon={Play} size={16} class="text-current" />
              <Text class="text-sm text-current">运行回测</Text>
            </Button>
          </View>
        </View>

        <If when={activeStrategy()}>
          <FieldDescription>{activeStrategy()?.description ?? ""}</FieldDescription>
        </If>
        <If when={barsSummary()}>
          <View class="flex-row flex-wrap items-center gap-2">
            <Badge variant="success" presentation="dot">行情已就绪</Badge>
            <Text class="text-xs text-muted-foreground">{barsSummary()}</Text>
          </View>
        </If>
        <If when={barsError()}>
          <FieldError>{barsError()}</FieldError>
        </If>

        <View class="grid grid-cols-2 gap-3 border-t border-border pt-3 md:grid-cols-3 xl:grid-cols-4">
          <If when={strategy() === "ma_cross"}>
            <Field class="min-w-0">
              <FieldLabel><Text>快速均线</Text></FieldLabel>
              <NumberInput
                value={fastPeriod()}
                onChange={({ value }) => fastPeriod.set(value)}
                min={1}
                max={120}
                step={1}
                accessibilityLabel="快速均线"
              />
            </Field>
            <Field class="min-w-0">
              <FieldLabel><Text>慢速均线</Text></FieldLabel>
              <NumberInput
                value={slowPeriod()}
                onChange={({ value }) => slowPeriod.set(value)}
                min={2}
                max={250}
                step={1}
                accessibilityLabel="慢速均线"
              />
            </Field>
          </If>
          <If when={strategy() === "rsi_reversion"}>
            <Field class="min-w-0">
              <FieldLabel><Text>RSI 周期</Text></FieldLabel>
              <NumberInput
                value={rsiPeriod()}
                onChange={({ value }) => rsiPeriod.set(value)}
                min={2}
                max={60}
                step={1}
                accessibilityLabel="RSI 周期"
              />
            </Field>
            <Field class="min-w-0">
              <FieldLabel><Text>买入阈值</Text></FieldLabel>
              <NumberInput
                value={rsiBuy()}
                onChange={({ value }) => rsiBuy.set(value)}
                min={0}
                max={100}
                step={1}
                accessibilityLabel="RSI 买入阈值"
              />
            </Field>
            <Field class="min-w-0">
              <FieldLabel><Text>卖出阈值</Text></FieldLabel>
              <NumberInput
                value={rsiSell()}
                onChange={({ value }) => rsiSell.set(value)}
                min={0}
                max={100}
                step={1}
                accessibilityLabel="卖出阈值"
              />
            </Field>
          </If>
          <Field class="min-w-0">
            <FieldLabel><Text>初始资金</Text></FieldLabel>
            <NumberInput
              value={initialCash()}
              onChange={({ value }) => initialCash.set(value)}
              min={1000}
              step={10000}
              accessibilityLabel="初始资金"
            />
          </Field>
          <Field class="min-w-0">
            <FieldLabel><Text>手续费 bps</Text></FieldLabel>
            <NumberInput
              value={commission()}
              onChange={({ value }) => commission.set(value)}
              min={0}
              max={1000}
              step={1}
              accessibilityLabel="手续费 bps"
            />
          </Field>
          <Field class="min-w-0">
            <FieldLabel><Text>滑点 bps</Text></FieldLabel>
            <NumberInput
              value={slippage()}
              onChange={({ value }) => slippage.set(value)}
              min={0}
              max={1000}
              step={1}
              accessibilityLabel="滑点"
            />
          </Field>
          <Field class="min-w-0">
            <FieldLabel><Text>仓位 %</Text></FieldLabel>
            <NumberInput
              value={positionPct()}
              onChange={({ value }) => positionPct.set(value)}
              min={1}
              max={100}
              step={5}
              accessibilityLabel="仓位 %"
            />
          </Field>
          <Field class="min-w-0">
            <FieldLabel><Text>无风险 %</Text></FieldLabel>
            <NumberInput
              value={riskFree()}
              onChange={({ value }) => riskFree.set(value)}
              min={0}
              max={20}
              step={0.5}
              accessibilityLabel="无风险 %"
            />
          </Field>
        </View>
        <If when={runError()}>
          <FieldError>{runError()}</FieldError>
        </If>
      </View>

      <If when={result()}>
        <ParameterizedResultPanel result={result()!} strategies={props.strategies} />
      </If>
      <If when={!result()}>
        <EmptyState
          icon={ChartColumn}
          title="尚未运行参数回测"
          description="输入股票代码并获取历史日线，选择策略与参数后运行，即可查看净值、回撤、月度表现与交易明细。"
        />
      </If>
    </View>
  );
}

// ---------------------------------------------------------------------------
// Archived AI advice backtest tab
// ---------------------------------------------------------------------------

function EvaluationSummary(props: { summary: BacktestSummary }) {
  const summary = () => props.summary;
  return (
    <View class="grid grid-cols-2 gap-3 md:grid-cols-4">
      <StatTile
        label="评估样本"
        value={String(summary().total_evaluations)}
        hint={`完成 ${summary().completed_count} · 数据不足 ${summary().insufficient_count}`}
        icon={History}
      />
      <StatTile
        label="方向命中率"
        value={fmtRate(summary().direction_accuracy_pct)}
        hint="命中 / (命中 + 未命中)"
        icon={Target}
        tone="success"
      />
      <StatTile
        label="胜率"
        value={fmtRate(summary().win_rate_pct)}
        hint={`盈 ${summary().win_count} · 亏 ${summary().loss_count} · 中性 ${summary().neutral_count}`}
        icon={ChartColumn}
      />
      <StatTile
        label="平均个股收益"
        signed={summary().avg_stock_return_pct}
        percent={true}
        hint="窗口内实际涨跌"
        icon={TrendingUp}
      />
      <StatTile
        label="平均模拟收益"
        signed={summary().avg_simulated_return_pct}
        percent={true}
        hint="按建议方向模拟"
        icon={Activity}
      />
      <StatTile
        label="止损触发率"
        value={fmtRate(summary().stop_loss_trigger_rate)}
        hint="窗口内触及止损位"
        icon={ShieldAlert}
        tone="warning"
      />
      <StatTile
        label="止盈触发率"
        value={fmtRate(summary().take_profit_trigger_rate)}
        hint="窗口内触及止盈位"
        icon={Target}
      />
    </View>
  );
}

function ResultDetailCard(props: { item: BacktestResultItem }) {
  const item = () => props.item;
  return (
    <View accessibilityLabel="后验明细" class="gap-3 rounded-(--radius-md) border border-border bg-card p-3">
      <View class="flex-row flex-wrap items-center justify-between gap-2">
        <Text class="text-sm font-semibold text-foreground">
          {item().stock_name ?? item().code} · 后验明细
        </Text>
        <View class="flex-row flex-wrap items-center gap-2">
          <Badge variant={outcomeTone(item().outcome)}>{outcomeText(item().outcome)}</Badge>
          <Badge variant="secondary">{evalStatusText(item().eval_status)}</Badge>
        </View>
      </View>
      <View class="grid grid-cols-1 gap-3 sm:grid-cols-2 xl:grid-cols-4">
        <MetricCell label="分析时间" value={fmtDateTime(item().analysis_created_at)} />
        <MetricCell label="评估窗口" value={`${item().eval_window_days} 个交易日`} />
        <MetricCell label="评估引擎" value={item().engine_version} />
        <MetricCell label="评估时间" value={fmtDateTime(item().evaluated_at)} />
      </View>
      <View class="flex-row flex-wrap gap-3">
        <MetricCell label="起始价" value={fmtPrice(item().start_price)} />
        <MetricCell label="区间最高" value={fmtPrice(item().max_high)} />
        <MetricCell label="区间最低" value={fmtPrice(item().min_low)} />
        <MetricCell label="结束收盘" value={fmtPrice(item().end_close)} />
      </View>
      <View class="flex-row flex-wrap gap-3">
        <MetricCell label="止损位" value={fmtPrice(item().stop_loss)} />
        <MetricCell label="止盈位" value={fmtPrice(item().take_profit)} />
        <MetricCell label="止损触发" value={hitText(item().hit_stop_loss)} />
        <MetricCell label="止盈触发" value={hitText(item().hit_take_profit)} />
      </View>
      <View class="grid grid-cols-1 gap-3 sm:grid-cols-2 xl:grid-cols-4">
        <MetricCell label="模拟入场" value={fmtPrice(item().simulated_entry_price)} />
        <MetricCell label="模拟出场" value={fmtPrice(item().simulated_exit_price)} />
        <MetricCell
          label="离场原因"
          value={item().simulated_exit_reason ? EXIT_REASON_LABEL[item().simulated_exit_reason!] ?? item().simulated_exit_reason! : "—"}
        />
        <MetricCell
          label="首次触及"
          value={item().first_hit ? `${EXIT_REASON_LABEL[item().first_hit!] ?? item().first_hit}${item().first_hit_date ? ` · ${item().first_hit_date}` : ""}` : "—"}
        />
      </View>
      <View class="flex-row flex-wrap gap-3">
        <MetricCell label="方向预期" value={DIRECTION_LABEL[item().direction_expected ?? ""] ?? (item().direction_expected || "—")} />
        <MetricCell label="实际走势" value={MOVEMENT_LABEL[item().actual_movement ?? ""] ?? (item().actual_movement || "—")} />
        <MetricCell label="方向判断" value={item().direction_correct === null ? "—" : item().direction_correct ? "方向正确" : "方向错误"} />
        <MetricCell label="操作建议" value={actionLabel(item().operation_advice)} />
      </View>
    </View>
  );
}

function EvaluationTab() {
  const tick = signal(0);
  const page = signal(1);

  const initial = decodeBacktestQuery(routeUrl());
  const codeInput = signal(initial.code);
  const windowInput = signal(initial.window === null ? "" : String(initial.window));
  const fromInput = signal(initial.from);
  const toInput = signal(initial.to);
  const filterError = signal("");
  const applied = signal(initial);

  const expanded = signal<number | null>(null);
  effect(() => {
    const next = decodeBacktestQuery(routeUrl());
    applied.set(next);
    codeInput.set(next.code);
    windowInput.set(next.window === null ? "" : String(next.window));
    fromInput.set(next.from);
    toInput.set(next.to);
    filterError.set("");
    expanded.set(null);
    page.set(1);
  });

  const runCode = signal("");
  const runWindow = signal<number | null>(10);
  const runLimit = signal<number | null>(200);
  const force = signal(false);
  const running = signal(false);
  const runError = signal("");
  const lastRun = signal<BacktestRunStats | null>(null);

  const perf = resource(
    () => `${tick()}|${applied().window ?? "all"}`,
    async (_key, { signal: abort }) =>
      fetchBacktestPerformance({ eval_window_days: applied().window ?? undefined }, abort),
  );
  const stockPerf = resource(
    () => `${tick()}|${applied().code}|${applied().window ?? "all"}`,
    async (_key, { signal: abort }) => {
      const code = applied().code.trim();
      if (!code) return null;
      try {
        return await fetchBacktestStockPerformance(
          code,
          { eval_window_days: applied().window ?? undefined },
          abort,
        );
      } catch (err) {
        if (isNotFound(err)) return null;
        throw err;
      }
    },
  );
  const results = resource(
    () =>
      `${tick()}|${applied().code}|${applied().window ?? "all"}|${applied().from}|${applied().to}|${page()}`,
    async (_key, { signal: abort }) =>
      fetchBacktestResults(
        {
          code: applied().code.trim() || undefined,
          eval_window_days: applied().window ?? undefined,
          analysis_date_from: applied().from.trim() || undefined,
          analysis_date_to: applied().to.trim() || undefined,
          page: page(),
          limit: PAGE_SIZE,
        },
        abort,
      ),
  );

  const items = (): BacktestResultItem[] => results()?.items ?? [];
  const total = () => results()?.total ?? 0;
  const pages = () => Math.max(1, Math.ceil(total() / PAGE_SIZE));
  const hasFilters = () =>
    applied().code !== "" || applied().window !== null || applied().from !== "" || applied().to !== "";
  const detailItem = () => items().find((item) => item.analysis_history_id === expanded()) ?? null;

  const serviceError = () => {
    if (results.error() && isServiceUnavailable(results.error())) return results.error();
    if (perf.error() && isServiceUnavailable(perf.error())) return perf.error();
    if (stockPerf.error() && isServiceUnavailable(stockPerf.error())) return stockPerf.error();
    return null;
  };
  const resultsError = () =>
    results.error() && !isServiceUnavailable(results.error()) ? results.error() : null;
  const perfError = () => {
    const err = perf.error();
    if (!err || isServiceUnavailable(err) || isNotFound(err)) return null;
    return err;
  };
  const stockPerfError = () => {
    const err = stockPerf.error();
    if (!err || isServiceUnavailable(err) || isNotFound(err)) return null;
    return err;
  };

  const applyFilters = () => {
    const from = fromInput().trim();
    const to = toInput().trim();
    if (from && to && from > to) {
      filterError.set("开始日期不能晚于结束日期");
      return;
    }
    if (from && !validFilterDate(from)) {
      filterError.set("开始日期格式应为 YYYY-MM-DD");
      return;
    }
    if (to && !validFilterDate(to)) {
      filterError.set("结束日期格式应为 YYYY-MM-DD");
      return;
    }
    filterError.set("");
    expanded.set(null);
    page.set(1);
    navigateQuery(encodeBacktestQuery({
      tab: "evaluation",
      code: codeInput().trim().toUpperCase(),
      window: windowInput() === "" ? null : Number(windowInput()),
      from,
      to,
    }));
    tick.set(tick() + 1);
  };

  const resetFilters = () => {
    codeInput.set("");
    windowInput.set("");
    fromInput.set("");
    toInput.set("");
    filterError.set("");
    expanded.set(null);
    page.set(1);
    navigateQuery(encodeBacktestQuery({ tab: "evaluation", code: "", window: null, from: "", to: "" }));
    tick.set(tick() + 1);
  };

  const runEvaluation = async () => {
    if (running()) return;
    if (runWindow() !== null && (runWindow()! <= 0 || runWindow()! > 250)) {
      runError.set("评估窗口需在 1 到 250 个交易日之间");
      return;
    }
    if (runLimit() === null || runLimit()! <= 0) {
      runError.set("处理上限必须大于 0");
      return;
    }
    runError.set("");
    running.set(true);
    try {
      const stats = await runBacktest({
        code: runCode().trim().toUpperCase() || undefined,
        eval_window_days: runWindow() ?? undefined,
        limit: runLimit()!,
        force: force(),
      });
      lastRun.set(stats);
      toast(`后验评估完成：处理 ${stats.processed} 条，保存 ${stats.saved} 条`, { kind: "success" });
      tick.set(tick() + 1);
    } catch (err) {
      runError.set(errorMessage(err));
    } finally {
      running.set(false);
    }
  };

  return (
    <View class="gap-4">
      <If when={serviceError()}>
        <DisabledAlert title="回测不可用" onRetry={() => results.refetch()} />
      </If>

      <View class="gap-3 rounded-(--radius-md) border border-border bg-card p-3">
        <View class="grid grid-cols-2 items-end gap-3 lg:grid-cols-[minmax(0,1fr)_140px_180px_auto_auto]">
          <Field class="col-span-2 min-w-0 lg:col-span-1">
            <FieldLabel><Text>股票代码</Text></FieldLabel>
            <Input
              value={runCode()}
              onChange={({ value }) => runCode.set(value)}
              placeholder="留空评估全部"
              accessibilityLabel="股票代码"
            />
          </Field>
          <Field class="min-w-0">
            <FieldLabel><Text>评估窗口</Text></FieldLabel>
            <NumberInput
              value={runWindow()}
              onChange={({ value }) => runWindow.set(value)}
              min={1}
              max={250}
              step={1}
              accessibilityLabel="评估窗口"
            />
          </Field>
          <Field class="min-w-0">
            <FieldLabel><Text>处理上限</Text></FieldLabel>
            <NumberInput
              value={runLimit()}
              onChange={({ value }) => runLimit.set(value)}
              min={1}
              max={2000}
              step={50}
              accessibilityLabel="处理上限"
            />
          </Field>
          <View class="flex-row items-center gap-2 pb-2">
            <Switch
              checked={force()}
              onChange={({ checked }) => force.set(checked)}
              accessibilityLabel="强制重评"
            >
              <Text class="text-sm text-foreground">强制重评</Text>
            </Switch>
          </View>
          <Button onPress={runEvaluation} loading={running()} accessibilityLabel="运行后验评估">
            <Icon icon={Play} size={16} class="text-current" />
            <Text class="text-sm text-current">运行后验评估</Text>
          </Button>
        </View>
        <FieldDescription>
          对已归档的 AI 分析建议按评估窗口回放行情，计算方向命中、止盈止损触发与模拟收益。
        </FieldDescription>
        <If when={runError()}>
          <FieldError>{runError()}</FieldError>
        </If>
        <If when={lastRun()}>
          <View class="flex-row flex-wrap gap-3 rounded-(--radius-sm) bg-muted/40 px-3 py-2">
            <MetricCell label="处理" value={String(lastRun()!.processed)} />
            <MetricCell label="保存" value={String(lastRun()!.saved)} />
            <MetricCell label="完成" value={String(lastRun()!.completed)} />
            <MetricCell label="数据不足" value={String(lastRun()!.insufficient)} />
            <MetricCell label="错误" value={String(lastRun()!.errors)} />
            <MetricCell label="窗口" value={`${lastRun()!.applied_eval_window_days} 日`} />
          </View>
        </If>
      </View>

      <If when={applied().from !== "" || applied().to !== ""}>
        <Text class="text-xs text-muted-foreground">日期仅筛选后验结果；整体与个股绩效按评估窗口汇总，不受日期范围限制。</Text>
      </If>
      <SectionHeading
        title="绩效汇总"
        meta={perf() && !perf.error() ? `窗口 ${perf()!.eval_window_days} 日 · ${perf()!.engine_version}` : "全部已评估建议"}
      />
      <If when={perfError()}>
        <ErrorAlert title="无法加载绩效汇总" error={perfError()} onRetry={() => perf.refetch()} />
      </If>
      <If when={perf.loading() && !perf()}>
        <LoadingCard rows={3} label="正在加载绩效汇总" />
      </If>
      <If when={perf() && !perf.error()}>
        <EvaluationSummary summary={perf()!} />
      </If>
      <If when={isNotFound(perf.error())}>
        <EmptyState
          icon={ChartColumn}
          title="还没有后验评估记录"
          description="每日分析归档后，点击「运行后验评估」即可按评估窗口回放行情并生成汇总。"
        />
      </If>

      <If when={applied().code !== ""}>
        <If when={stockPerfError()}>
          <ErrorAlert title="无法加载个股绩效" error={stockPerfError()} onRetry={() => stockPerf.refetch()} />
        </If>
        <If when={stockPerf()}>
          <View accessibilityLabel="个股绩效汇总" class="grid grid-cols-2 items-center gap-3 rounded-(--radius-md) border border-border bg-card px-3 py-2 sm:grid-cols-3 xl:grid-cols-6">
            <Badge variant="secondary" presentation="dot">个股绩效 {applied().code}</Badge>
            <MetricCell label="样本" value={String(stockPerf()!.total_evaluations)} />
            <MetricCell label="命中率" value={fmtRate(stockPerf()!.direction_accuracy_pct)} />
            <MetricCell label="胜率" value={fmtRate(stockPerf()!.win_rate_pct)} />
            <MetricCell label="平均个股收益" value={fmtRate(stockPerf()!.avg_stock_return_pct)} />
            <MetricCell label="平均模拟收益" value={fmtRate(stockPerf()!.avg_simulated_return_pct)} />
          </View>
        </If>
      </If>

      <SectionHeading title="后验结果" meta={`${total()} 条记录`} />

      <View class="grid grid-cols-2 items-end gap-3 rounded-(--radius-md) border border-border bg-card p-3 md:grid-cols-4 xl:grid-cols-[repeat(4,minmax(0,1fr))_auto]">
        <Field class="min-w-0">
          <FieldLabel><Text>筛选代码</Text></FieldLabel>
          <Input
            value={codeInput()}
            onChange={({ value }) => codeInput.set(value)}
            onSubmit={applyFilters}
            placeholder="例如 600519"
            accessibilityLabel="筛选代码"
          />
        </Field>
        <Field class="min-w-0">
          <FieldLabel><Text>评估窗口</Text></FieldLabel>
          <Select
            items={EVAL_WINDOW_ITEMS}
            value={windowInput() || ""}
            onChange={({ value }) => windowInput.set(value ?? "")}
            accessibilityLabel="后验筛选窗口"
          />
        </Field>
        <Field class="min-w-0">
          <FieldLabel><Text>开始日期</Text></FieldLabel>
          <Input
            value={fromInput()}
            onChange={({ value }) => fromInput.set(value)}
            onSubmit={applyFilters}
            placeholder="YYYY-MM-DD"
            accessibilityLabel="后验开始日期"
          />
        </Field>
        <Field class="min-w-0">
          <FieldLabel><Text>结束日期</Text></FieldLabel>
          <Input
            value={toInput()}
            onChange={({ value }) => toInput.set(value)}
            onSubmit={applyFilters}
            placeholder="YYYY-MM-DD"
            accessibilityLabel="后验结束日期"
          />
        </Field>
        <View class="col-span-2 flex flex-row items-center gap-2 md:col-span-4 xl:col-span-1 xl:justify-end">
          <Button onPress={applyFilters} accessibilityLabel="查询后验结果">
            <Icon icon={RefreshCw} size={16} class="text-current" />
            <Text class="text-sm text-current">查询</Text>
          </Button>
          <Button variant="ghost" onPress={resetFilters} accessibilityLabel="重置后验筛选">
            <Text class="text-sm text-current">重置</Text>
          </Button>
        </View>
      </View>
      <If when={filterError()}>
        <FieldError>{filterError()}</FieldError>
      </If>

      <If when={resultsError()}>
        <ErrorAlert title="无法加载后验结果" error={resultsError()} onRetry={() => results.refetch()} />
      </If>
      <If when={results.loading() && !results()}>
        <LoadingCard rows={4} label="正在加载后验结果" />
      </If>
      <If when={!results.loading() && items().length === 0 && !results.error()}>
        <EmptyState
          icon={History}
          title={hasFilters() ? "没有符合条件的后验记录" : "还没有后验结果"}
          description={
            hasFilters()
              ? "调整股票代码、评估窗口或分析日期范围后重新查询。"
              : "运行后验评估后，每条已归档分析的命中情况与模拟收益会出现在这里。"
          }
        />
      </If>
      <If when={items().length > 0}>
        <View class="flex-row flex-wrap items-center justify-between gap-2">
          <Text class="text-sm text-muted-foreground">共 {total()} 条后验记录</Text>
          <Text class="text-xs text-muted-foreground">第 {page()} / {pages()} 页</Text>
        </View>
        <View class="overflow-hidden rounded-(--radius-md) border border-border bg-card">
          <Scroll horizontal class="w-full" accessibilityLabel="后验横向滚动">
          <Table class="min-w-[730px]" size="sm" accessibilityLabel="后验结果">
            <TableHeader>
              <TableRow>
                <TableHead class="w-[104px] flex-none px-3">分析日期</TableHead>
                <TableHead class="w-[140px] flex-none px-2">股票</TableHead>
                <TableHead class="w-[82px] flex-none px-2">建议</TableHead>
                <TableHead class="w-[92px] flex-none items-end px-2">区间收益</TableHead>
                <TableHead class="w-[92px] flex-none items-end px-2">模拟收益</TableHead>
                <TableHead class="w-[76px] flex-none px-2">结果</TableHead>
                <TableHead class="w-[80px] flex-none px-2">方向</TableHead>
                <TableHead class="w-[64px] flex-none items-end px-2">明细</TableHead>
              </TableRow>
            </TableHeader>
            <TableBody>
              <Each of={items()} key={(item) => item.analysis_history_id}>
                {(item) => (
                  <EvaluationRow
                    item={item()}
                    expanded={expanded() === item().analysis_history_id}
                    onToggle={() =>
                      expanded.set(expanded() === item().analysis_history_id ? null : item().analysis_history_id)
                    }
                  />
                )}
              </Each>
            </TableBody>
          </Table>
          </Scroll>
        </View>
      </If>

      <If when={detailItem()}>
        <ResultDetailCard item={detailItem()!} />
      </If>

      <If when={total() > PAGE_SIZE}>
        <View class="flex-row items-center justify-center gap-2">
          <Button
            variant="outline"
            size="sm"
            disabled={page() <= 1}
            onPress={() => {
              expanded.set(null);
              page.set(page() - 1);
            }}
            accessibilityLabel="后验上一页"
          >
            <Icon icon={ChevronLeft} size={14} class="text-current" />
            <Text class="text-sm text-current">上一页</Text>
          </Button>
          <Text class="font-mono text-xs tabular-nums text-muted-foreground">{page()} / {pages()}</Text>
          <Button
            variant="outline"
            size="sm"
            disabled={page() >= pages()}
            onPress={() => {
              expanded.set(null);
              page.set(page() + 1);
            }}
            accessibilityLabel="后验下一页"
          >
            <Text class="text-sm text-current">下一页</Text>
            <Icon icon={ChevronRight} size={14} class="text-current" />
          </Button>
        </View>
      </If>
    </View>
  );
}

function EvaluationRow(props: { item: BacktestResultItem; expanded: boolean; onToggle: () => void }) {
  const item = () => props.item;
  return (
    <TableRow>
      <TableCell class="w-[104px] flex-none px-3">
        <Text class="font-mono text-xs text-muted-foreground">{item().analysis_date ?? "—"}</Text>
      </TableCell>
      <TableCell class="w-[140px] flex-none px-2">
        <View class="gap-0">
          <Text class="truncate text-sm font-medium text-foreground">{item().stock_name ?? item().code}</Text>
          <Text class="truncate font-mono text-xs text-muted-foreground">{item().code}</Text>
        </View>
      </TableCell>
      <TableCell class="w-[82px] flex-none px-2">
        <Badge variant={item().operation_advice === "sell" || item().operation_advice === "avoid" ? "destructive" : "secondary"}>
          {actionLabel(item().operation_advice)}
        </Badge>
      </TableCell>
      <TableCell class="w-[92px] flex-none items-end px-2">
        <SignedNumber value={item().stock_return_pct} percent={true} size="sm" />
      </TableCell>
      <TableCell class="w-[92px] flex-none items-end px-2">
        <SignedNumber value={item().simulated_return_pct} percent={true} size="sm" />
      </TableCell>
      <TableCell class="w-[76px] flex-none px-2">
        <Badge variant={outcomeTone(item().outcome)}>{outcomeText(item().outcome)}</Badge>
      </TableCell>
      <TableCell class="w-[80px] flex-none px-2">
        <If when={item().direction_correct === true}>
          <Badge variant="success">正确</Badge>
        </If>
        <If when={item().direction_correct === false}>
          <Badge variant="destructive">错误</Badge>
        </If>
        <If when={item().direction_correct === null}>
          <Text class="text-xs text-muted-foreground">—</Text>
        </If>
      </TableCell>
      <TableCell class="w-[64px] flex-none items-end px-2">
        <Button
          variant="ghost"
          iconOnly
          size="xs"
          onPress={props.onToggle}
          accessibilityState={{ expanded: props.expanded }}
          accessibilityLabel={props.expanded ? `收起后验明细 ${item().analysis_history_id}` : `展开后验明细 ${item().analysis_history_id}`}
        >
          <Icon icon={props.expanded ? ChevronUp : ChevronDown} size={14} class="text-current" />
        </Button>
      </TableCell>
    </TableRow>
  );
}

// ---------------------------------------------------------------------------
// Page
// ---------------------------------------------------------------------------

function localizedBacktestWarning(value: string): string {
  if (/Open position was marked to the final close at window end/i.test(value)) {
    return "回测窗口结束时仍有持仓，已按窗口最后收盘价平仓计算。";
  }
  return value;
}

export function BacktestPage() {
  const tab = () => decodeBacktestQuery(routeUrl()).tab;
  const strategies = resource(async ({ signal: abort }) => {
    const response = await fetchBacktestStrategies(abort);
    return response.strategies;
  });

  const serviceError = () =>
    strategies.error() && isServiceUnavailable(strategies.error()) ? strategies.error() : null;
  const strategyError = () =>
    strategies.error() && !isServiceUnavailable(strategies.error()) ? strategies.error() : null;

  return (
    <Scroll accessibilityLabel="回测页面滚动" class="flex-1 min-h-0" contentClass="gap-4 p-4 md:p-6">
      <PageHeader
        title="历史回测"
        description="参数化策略回测与 AI 决策建议后验评估。"
        action={
          <Button
            variant="outline"
            onPress={() => strategies.refetch()}
            loading={strategies.loading()}
            accessibilityLabel="刷新回测策略"
          >
            <Icon icon={RefreshCw} size={16} class="text-current" />
            <Text class="text-sm text-current">刷新</Text>
          </Button>
        }
      />

      <If when={serviceError()}>
        <DisabledAlert title="回测不可用" onRetry={() => strategies.refetch()} />
      </If>
      <If when={strategyError()}>
        <ErrorAlert title="无法加载回测策略" error={strategyError()} onRetry={() => strategies.refetch()} />
      </If>
      <If when={strategies.loading() && !strategies()}>
        <LoadingCard rows={4} label="正在加载回测策略" />
      </If>
      <If when={strategies() && !strategies.error()}>
        <Tabs value={tab()} onChange={({ value }) => navigateQuery(encodeBacktestQuery({ ...decodeBacktestQuery(routeUrl()), tab: value }))} class="min-h-0">
          <TabsList variant="line" size="sm" accessibilityLabel="回测视图">
            <TabsTrigger value="parameterized" selected={tab() === "parameterized"}>参数回测</TabsTrigger>
            <TabsTrigger value="evaluation" selected={tab() === "evaluation"}>建议后验</TabsTrigger>
          </TabsList>
          <TabsContent value="parameterized" class="min-w-0 pt-3">
            <ParameterizedTab strategies={strategies()!} />
          </TabsContent>
          <TabsContent value="evaluation" class="min-w-0 pt-3">
            <EvaluationTab />
          </TabsContent>
        </Tabs>
      </If>
    </Scroll>
  );
}
