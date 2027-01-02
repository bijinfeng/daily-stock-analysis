import { Scroll, Text, View, cleanup, effect, resource, signal } from "nsh";
import { navigateQuery, routeUrl } from "../router";
import { decodeScreenerQuery, encodeScreenerQuery, type ScreenerQuery } from "../route-query";
import { Icon } from "nsh-icon";
import {
  Bookmark,
  Braces,
  ChartColumn,
  ChevronDown,
  Check,
  CircleAlert,
  CircleCheck,
  History,
  ListChecks,
  ListFilter,
  Play,
  RefreshCw,
  Search,
  Sparkles,
  Trash2,
} from "nsh-icon-lucide";
import {
  Accordion,
  AccordionItem,
  AccordionPanel,
  AccordionTrigger,
  Alert,
  AlertDescription,
  AlertTitle,
  AlertDialog,
  AlertDialogAction,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
  Badge,
  Field,
  FieldDescription,
  FieldLabel,
  FieldError,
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
  type SelectItem,
} from "nsh-ui";
import { Button, Input, NumberInput, Select, Switch, TabsTrigger, Textarea } from "../components/ui";
import {
  analyzeScreeningTop,
  checkScreeningHardFilters,
  createScreeningView,
  deleteScreeningView,
  errorMessage,
  fetchScreeningHistory,
  fetchScreeningHotspots,
  fetchScreeningRun,
  fetchScreeningStatus,
  fetchScreeningStrategies,
  fetchScreeningViews,
  isServiceUnavailable,
  promoteScreeningRun,
  runScreening,
  type ScreeningCheckItem,
  type ScreeningCheckResult,
  type ScreeningAnalyzeTopResult,
  type ScreeningHotspots,
  type ScreeningPick,
  type ScreeningPromoteResult,
  type ScreeningStatusInfo,
  type ScreeningResult,
  type ScreeningRunSummary,
  type ScreeningSavedView,
  type ScreeningStrategyInfo,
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
import { fmtAmount, fmtDateTime, fmtPct, fmtPrice } from "../format";

const MARKET_ITEMS: SelectItem[] = [
  { value: "cn", title: "A 股" },
  { value: "us", title: "美股" },
];
const MARKET_LABEL: Record<string, string> = { cn: "A 股", us: "美股", hk: "港股" };
const CATEGORY_LABEL: Record<string, string> = {
  framework: "综合",
  income: "收益",
  momentum: "动量",
  quality: "质量",
  reversal: "反转",
  trend: "趋势",
  value: "价值",
};
const RISK_PROFILE_LABEL: Record<string, string> = {
  defensive: "稳健",
  balanced: "均衡",
  aggressive: "进取",
};
const HOLDING_LABEL: Record<string, string> = {
  short_term: "短线",
  swing: "波段",
  watchlist: "观察池",
  long_term: "长期",
};
const CAPITAL_LABEL: Record<string, string> = {
  high_liquidity: "高流动性",
  medium_liquidity: "中流动性",
  small_cap: "小盘",
};
const RISK_LEVEL_LABEL: Record<string, string> = {
  high: "高风险",
  medium: "中风险",
  low: "低风险",
  unknown: "待评估",
};
const FACTOR_LABEL: Record<string, string> = {
  value: "估值",
  stability: "稳定性",
  liquidity: "流动性",
  momentum: "动量",
  activity: "活跃度",
  reversal: "反转",
  size: "规模",
  theme_heat: "题材热度",
  topic_alignment: "题材匹配",
  quality: "质量",
  growth: "成长",
};

/** Demo rows used by the "载入示例快照" action. Mirrors
 * `plugins/screening-core/tests/golden.rs::rich_rows` so a fresh install can
 * exercise the whole pipeline without a market data provider. */
const SAMPLE_ROWS: Record<string, unknown>[] = [
  {
    code: "600001",
    name: "示例银行",
    price: 10,
    amount: 500_000_000,
    total_mv: 60_000_000_000,
    pe_ratio: 6,
    pb_ratio: 0.8,
    turnover_rate: 2.5,
    volume_ratio: 1.3,
    change_pct: 1.5,
    change_60d: 8,
    signal_score: 62,
    macd_status: "bullish",
    rsi_status: "neutral",
    ma_bullish: true,
    price_above_ma20: true,
    breakout_20d_pct: 2,
    range_20d_pct: 12,
    volume_ratio_20d: 1.1,
    body_pct: 0.9,
    pullback_to_ma20_pct: 1.5,
    consolidation_days_20d: 10,
    volatility_20d_pct: 22,
    max_drawdown_20d_pct: -5,
    atr_20_pct: 2.8,
    daily_quality_score: 92,
    daily_quality_flags: "",
    industry: "银行",
    concepts: "金融科技",
    board_heat_score: 71,
    board_heat_trend_score: 3,
    board_heat_observations: 4,
    board_heat_persistence_score: 68,
    board_heat_cooling_score: 2,
    board_heat_summary: "银行:rank:3",
  },
  {
    code: "000002",
    name: "示例半导体",
    price: 25,
    amount: 120_000_000,
    total_mv: 20_000_000_000,
    pe_ratio: 12,
    pb_ratio: 1.4,
    turnover_rate: 4.5,
    volume_ratio: 2.4,
    change_pct: 5.8,
    change_60d: 28,
    signal_score: 55,
    macd_status: "bullish",
    rsi_status: "overbought",
    ma_bullish: true,
    price_above_ma20: true,
    breakout_20d_pct: 6,
    range_20d_pct: 20,
    volume_ratio_20d: 1.8,
    body_pct: 1.6,
    pullback_to_ma20_pct: 6.2,
    consolidation_days_20d: 5,
    volatility_20d_pct: 38,
    max_drawdown_20d_pct: -11,
    atr_20_pct: 5.4,
    daily_quality_score: 78,
    daily_quality_flags: "stale_cache",
    industry: "半导体",
    concepts: "AI算力",
    board_heat_score: 88,
    board_heat_trend_score: -2,
    board_heat_observations: 3,
    board_heat_persistence_score: 55,
    board_heat_cooling_score: 5,
    board_heat_summary: "半导体:rank:1",
  },
  {
    code: "300003",
    name: "示例地产",
    price: 8,
    amount: 90_000_000,
    total_mv: 9_000_000_000,
    pe_ratio: -12,
    pb_ratio: 3.2,
    turnover_rate: 0,
    volume_ratio: 0.7,
    change_pct: -3.2,
    change_60d: -22,
    signal_score: 42,
    macd_status: "bearish",
    rsi_status: "oversold",
    ma_bullish: false,
    price_above_ma20: false,
    breakout_20d_pct: -6,
    range_20d_pct: 30,
    volume_ratio_20d: 0.9,
    body_pct: 0.3,
    pullback_to_ma20_pct: -3.5,
    consolidation_days_20d: 14,
    volatility_20d_pct: 48,
    max_drawdown_20d_pct: -15,
    atr_20_pct: 7,
    daily_quality_score: 62,
    daily_quality_flags: "fetch_failed;stale_cache",
    industry: "房地产",
    concepts: "地产链",
    board_heat_score: 45,
    board_heat_trend_score: 1,
    board_heat_observations: 1,
    board_heat_persistence_score: 40,
    board_heat_cooling_score: 9,
    board_heat_summary: "房地产:rank:7",
  },
];

const SAMPLE_SNAPSHOT = {
  code: "600000",
  name: "示例股份",
  amount: 100_000_000,
  price: 10,
  total_mv: 10_000_000_000,
  pe_ratio: 8,
  pb_ratio: 1,
  change_pct: 0,
};

const FILTER_LABEL: Record<string, string> = {
  exclude_st: "排除 ST 股",
  price_min: "最低价格",
  price_max: "最高价格",
  amount_min: "最低成交额",
  market_cap_min: "最低总市值",
  market_cap_max: "最高总市值",
  pe_ttm_min: "市盈率下限",
  pe_ttm_max: "市盈率上限",
  pb_min: "市净率下限",
  pb_max: "市净率上限",
  volume_ratio_min: "最低量比",
  turnover_rate_min: "最低换手率",
  change_pct_min: "最低涨跌幅",
  change_pct_max: "最高涨跌幅",
  change_60d_min: "60 日涨幅下限",
  change_60d_max: "60 日涨幅上限",
  require_ma_bullish: "均线多头排列",
  require_price_above_ma20: "站上 20 日均线",
  signal_score_min: "最低信号分",
  macd_status_whitelist: "MACD 状态白名单",
  rsi_status_whitelist: "RSI 状态白名单",
  breakout_20d_pct_min: "20 日突破幅度下限",
  breakout_20d_pct_max: "20 日突破幅度上限",
  range_20d_pct_max: "20 日振幅上限",
  volume_ratio_20d_min: "20 日量比下限",
  volume_ratio_20d_max: "20 日量比上限",
  body_pct_min: "K 线实体下限",
  body_pct_max: "K 线实体上限",
  pullback_to_ma20_pct_min: "回踩 20 日线幅度下限",
  pullback_to_ma20_pct_max: "回踩 20 日线幅度上限",
  consolidation_days_20d_min: "20 日整理天数下限",
  consolidation_days_20d_max: "20 日整理天数上限",
  volatility_20d_pct_min: "20 日波动率下限",
  volatility_20d_pct_max: "20 日波动率上限",
  max_drawdown_20d_pct_min: "20 日最大回撤下限",
  max_drawdown_20d_pct_max: "20 日最大回撤上限",
  atr_20_pct_min: "20 日 ATR 下限",
  atr_20_pct_max: "20 日 ATR 上限",
};

const FIELD_LABEL: Record<string, string> = {
  name: "名称",
  code: "代码",
  price: "价格",
  amount: "成交额",
  total_mv: "总市值",
  market_cap: "总市值",
  pe_ratio: "市盈率",
  pe_ttm: "市盈率（TTM）",
  pb_ratio: "市净率",
  pb: "市净率",
  turnover_rate: "换手率",
  volume_ratio: "量比",
  change_pct: "涨跌幅",
  change_60d: "60 日涨幅",
  ma_bullish: "均线多头",
  price_above_ma20: "站上 20 日线",
  signal_score: "信号分",
  macd_status: "MACD 状态",
  rsi_status: "RSI 状态",
  breakout_20d_pct: "20 日突破幅度",
  range_20d_pct: "20 日振幅",
  volume_ratio_20d: "20 日量比",
  body_pct: "实体幅度",
  pullback_to_ma20_pct: "回踩 20 日线幅度",
  consolidation_days_20d: "20 日整理天数",
  volatility_20d_pct: "20 日波动率",
  max_drawdown_20d_pct: "20 日最大回撤",
  atr_20_pct: "20 日 ATR",
  volume: "成交量",
  close: "收盘价",
  open: "开盘价",
  high: "最高价",
  low: "最低价",
  industry: "行业",
  concepts: "概念",
  board_heat_score: "板块热度",
};

function filterLabel(name: string): string {
  return FILTER_LABEL[name] ?? name;
}

function fieldLabel(name: string | null | undefined): string {
  if (!name) return "—";
  return FIELD_LABEL[name] ?? name;
}

function snapshotSourceLabel(source: string | null | undefined): string {
  const map: Record<string, string> = {
    request: "调用方快照",
    supplied_snapshot: "调用方快照",
    api: "数据接口",
    cache: "本地缓存",
    provider: "行情数据源",
  };
  if (!source) return "调用方快照";
  return map[source] ?? source;
}

function degradationLabel(items: string[]): string {
  const parts: string[] = [];
  for (const raw of items) {
    if (/portfolio concentration/i.test(raw)) {
      if (!parts.includes("组合集中度约束已调整权重")) parts.push("组合集中度约束已调整权重");
    } else if (/degrad/i.test(raw)) {
      if (!parts.includes("已启用降级保护")) parts.push("已启用降级保护");
    } else if (/[\u4e00-\u9fff]/.test(raw)) {
      parts.push(raw);
    } else if (/error|fail/i.test(raw)) {
      if (!parts.includes("部分数据源不可用，已回退")) parts.push("部分数据源不可用，已回退");
    } else {
      if (!parts.includes("部分选股环节已降级")) parts.push("部分选股环节已降级");
    }
  }
  return parts.join("；");
}

const CHECK_STATUS: Record<string, { label: string; tone: BadgeVariant }> = {
  pass: { label: "通过", tone: "success" },
  fail: { label: "未通过", tone: "destructive" },
  missing: { label: "缺数据", tone: "warning" },
};

function strategyMarkets(strategy: ScreeningStrategyInfo): string[] {
  return strategy.market_scope.length > 0 ? strategy.market_scope : ["cn"];
}

function strategiesForMarket(list: ScreeningStrategyInfo[], market: string): ScreeningStrategyInfo[] {
  return list.filter((item) => strategyMarkets(item).includes(market));
}

/** Pick a sensible default strategy whenever the market changes. */
function defaultStrategy(list: ScreeningStrategyInfo[], market: string): string {
  if (market === "us") {
    return list.find((item) => item.name === "us_momentum_quality")?.name ?? list[0]?.name ?? "";
  }
  return list.find((item) => item.name === "dual_low")?.name ?? list[0]?.name ?? "";
}

function strategyName(list: ScreeningStrategyInfo[], name: string): string {
  return list.find((item) => item.name === name)?.display_name ?? name;
}

function fmtScore(value: number | null | undefined): string {
  if (value === null || value === undefined || !Number.isFinite(value)) return "—";
  return value.toFixed(2);
}

function fmtMultiple(value: number | null | undefined): string {
  if (value === null || value === undefined || !Number.isFinite(value)) return "—";
  return value.toFixed(2);
}

function factorTotal(weights: [string, number][]): number {
  return weights.reduce((sum, [, weight]) => sum + weight, 0);
}

interface ParsedRows {
  rows: Record<string, unknown>[];
  error: string | null;
}

/** Accept either a JSON array of rows or a single JSON snapshot object. */
function parseRowsInput(text: string): ParsedRows {
  const trimmed = text.trim();
  if (!trimmed) return { rows: [], error: "请输入 JSON 快照数组，或点击「载入示例快照」" };
  let parsed: unknown;
  try {
    parsed = JSON.parse(trimmed);
  } catch (err) {
    const message = err instanceof Error ? err.message : String(err);
    const posMatch = /position (\d+)/.exec(message);
    let where = "";
    if (posMatch) {
      const pos = Number(posMatch[1]);
      const line = trimmed.slice(0, pos).split("\n").length;
      where = `（第 ${line} 行附近）`;
    }
    return { rows: [], error: `JSON 格式错误：请检查括号、引号与逗号是否配对${where}` };
  }
  if (Array.isArray(parsed)) {
    if (parsed.length === 0) return { rows: [], error: "JSON 数组为空，至少需要一行快照" };
    if (parsed.some((item) => typeof item !== "object" || item === null || Array.isArray(item))) {
      return { rows: [], error: "数组的每一项都必须是 JSON 对象" };
    }
    return { rows: parsed as Record<string, unknown>[], error: null };
  }
  if (typeof parsed === "object" && parsed !== null) {
    return { rows: [parsed as Record<string, unknown>], error: null };
  }
  return { rows: [], error: "请输入 JSON 对象或对象数组" };
}

// ---------------------------------------------------------------------------
// Strategy detail
// ---------------------------------------------------------------------------

function StrategyDetail(props: { strategy: ScreeningStrategyInfo; hideDescription?: boolean }) {
  const strategy = () => props.strategy;
  const weights = () => strategy().factor_weights;
  const total = () => factorTotal(weights());
  return (
    <View class="gap-3">
      <If when={!props.hideDescription}>
        <Text class="text-sm leading-5 text-muted-foreground">{strategy().description || "暂无描述。"}</Text>
      </If>

      <View class="flex-row flex-wrap gap-3">
        <MetricCell label="分类" value={CATEGORY_LABEL[strategy().category] ?? strategy().category} />
        <MetricCell
          label="风险画像"
          value={RISK_PROFILE_LABEL[strategy().style.risk_profile] ?? strategy().style.risk_profile}
        />
        <MetricCell
          label="持有周期"
          value={HOLDING_LABEL[strategy().style.holding_period] ?? strategy().style.holding_period}
        />
        <MetricCell
          label="资金画像"
          value={CAPITAL_LABEL[strategy().style.capital_profile] ?? strategy().style.capital_profile}
        />
        <MetricCell label="版本" value={strategy().version} />
      </View>

      <View class="gap-1.5">
        <Text class="text-xs font-medium text-muted-foreground">因子权重</Text>
        <View class="flex-row flex-wrap items-center gap-1.5">
          <Each of={weights()} key={(pair) => pair[0]}>
            {(pair) => {
              const share = () => (total() > 0 ? `${((pair()[1] / total()) * 100).toFixed(0)}%` : "—");
              return (
                <Badge variant="secondary">
                  {FACTOR_LABEL[pair()[0]] ?? pair()[0]} {share()}
                </Badge>
              );
            }}
          </Each>
        </View>
      </View>

      <View class="flex-row flex-wrap gap-x-5 gap-y-2">
        <View class="min-w-[200px] flex-1 gap-1">
          <Text class="text-xs font-medium text-muted-foreground">硬过滤（{strategy().active_filters.length} 项）</Text>
          <If when={strategy().active_filters.length > 0}>
            <View class="flex-row flex-wrap items-center gap-1">
              <Each of={strategy().active_filters} key={(name) => name}>
                {(name) => <Badge variant="outline">{name()}</Badge>}
              </Each>
            </View>
          </If>
          <If when={strategy().active_filters.length === 0}>
            <Text class="text-xs text-muted-foreground">无硬过滤约束</Text>
          </If>
        </View>
        <View class="min-w-[200px] flex-1 gap-1">
          <Text class="text-xs font-medium text-muted-foreground">快照字段</Text>
          <View class="flex-row flex-wrap items-center gap-1">
            <Each of={strategy().required_snapshot_fields} key={(name) => name}>
              {(name) => <Badge variant="outline">{name()}</Badge>}
            </Each>
          </View>
        </View>
        <View class="min-w-[200px] flex-1 gap-1">
          <Text class="text-xs font-medium text-muted-foreground">日线字段</Text>
          <If when={strategy().required_daily_fields.length > 0}>
            <View class="flex-row flex-wrap items-center gap-1">
              <Each of={strategy().required_daily_fields} key={(name) => name}>
                {(name) => <Badge variant="outline">{name()}</Badge>}
              </Each>
            </View>
          </If>
          <If when={strategy().required_daily_fields.length === 0}>
            <Text class="text-xs text-muted-foreground">无需日线扩展字段</Text>
          </If>
        </View>
      </View>
    </View>
  );
}

// ---------------------------------------------------------------------------
// Strategy catalog tab
// ---------------------------------------------------------------------------

function StrategyCatalog(props: {
  strategies: ScreeningStrategyInfo[];
  selected: string;
  market: string;
  onSelect: (name: string) => void;
  onMarket: (market: string) => void;
  search: string;
  onSearch: (value: string) => void;
}) {
  const query = () => props.search;
  const market = () => props.market;
  const all = () => strategiesForMarket(props.strategies, market());
  const needle = () => query().trim().toLowerCase();
  const filtered = () => {
    const term = needle();
    if (!term) return all();
    return all().filter(
      (item) =>
        item.name.includes(term) ||
        item.display_name.toLowerCase().includes(term) ||
        item.description.toLowerCase().includes(term) ||
        item.tags.some((tag) => tag.toLowerCase().includes(term)),
    );
  };
  const current = () => props.strategies.find((item) => item.name === props.selected) ?? null;
  const detail = signal("");
  const openDetail = (name: string) => {
    detail.set(detail() === name ? "" : name);
    props.onSelect(name);
  };

  return (
    <View class="gap-4">
      <View class="flex-row flex-wrap items-end gap-2 rounded-(--radius-md) border border-border bg-card p-3">
        <Field class="w-[136px] flex-none">
          <FieldLabel>
            <Text>市场</Text>
          </FieldLabel>
          <Select
            items={MARKET_ITEMS}
            value={market()}
            onChange={({ value }) => {
              if (value) props.onMarket(value);
            }}
            accessibilityLabel="策略市场"
          />
        </Field>
        <Field class="min-w-[200px] flex-1">
          <FieldLabel>
            <Text>搜索策略</Text>
          </FieldLabel>
          <Input
            value={query()}
            onChange={({ value }) => props.onSearch(value)}
            placeholder="按名称、标签或描述过滤"
            accessibilityLabel="搜索策略"
            cleanable={true}
          />
        </Field>
        <Badge variant="secondary">{filtered().length} / {all().length} 个策略</Badge>
      </View>

      <If when={filtered().length === 0}>
        <EmptyState
          icon={ListFilter}
          title="没有匹配的选股策略"
          description={`${MARKET_LABEL[market()] ?? market()} 市场下暂无符合关键词的策略。`}
        />
      </If>

      <View class="flex-row flex-wrap gap-3">
        <Each of={filtered()} key={(item) => item.name}>
          {(item) => {
            const active = () => item().name === props.selected;
            return (
              <View class={`flex min-w-[300px] flex-1 flex-col gap-2 rounded-(--radius-md) border bg-card p-3 ${active() ? "border-primary" : "border-border"}`}>
                <View class="flex-row flex-wrap items-start justify-between gap-2">
                  <View class="min-w-0 flex-1 gap-0.5">
                    <View class="flex-row flex-wrap items-center gap-1.5">
                      <Text class="truncate text-sm font-semibold text-foreground">{item().display_name}</Text>
                      <If when={active()}>
                        <Badge variant="success" presentation="dot">已选用</Badge>
                      </If>
                    </View>
                    <Text class="truncate font-mono text-xs text-muted-foreground">{item().name}</Text>
                  </View>
                  <View class="flex-row items-center gap-1">
                    <Badge variant="info">{item().style.ui_badge || CATEGORY_LABEL[item().category] || item().category}</Badge>
                    <Badge variant="secondary">v{item().version}</Badge>
                  </View>
                </View>
                <Text class="text-xs leading-5 text-muted-foreground">{item().description}</Text>
                <View class="flex-row flex-wrap items-center gap-1">
                  <Badge variant="outline">
                    {strategyMarkets(item()).map((code) => MARKET_LABEL[code] ?? code).join(" / ")}
                  </Badge>
                  <Badge variant="secondary">{item().active_filters.length} 项硬过滤</Badge>
                  <Badge variant="secondary">{item().factor_weights.length} 个因子</Badge>
                </View>
                <View class="mt-auto flex-row flex-wrap items-center gap-2">
                  <Button
                    variant={active() ? "secondary" : "outline"}
                    size="sm"
                    onPress={() => props.onSelect(item().name)}
                    accessibilityLabel={`选用策略 ${item().display_name}`}
                  >
                    <Icon icon={active() ? CircleCheck : Check} size={14} class="text-current" />
                    <Text class="text-sm text-current">{active() ? "已选用" : "选用"}</Text>
                  </Button>
                  <Button
                    variant="ghost"
                    size="sm"
                    onPress={() => openDetail(item().name)}
                    expanded={detail() === item().name}
                    expandable
                    accessibilityLabel={`查看策略 ${item().display_name}`}
                  >
                    <Icon icon={Bookmark} size={14} class="text-current" />
                    <Text class="text-sm text-current">{detail() === item().name ? "收起" : "详情"}</Text>
                  </Button>
                </View>
                <If when={detail() === item().name}>
                  <View class="border-t border-border pt-2">
                    <StrategyDetail strategy={item()} hideDescription={true} />
                  </View>
                </If>
              </View>
            );
          }}
        </Each>
      </View>

      <If when={current() && detail() === ""}>
        <Alert variant="info" icon="info" role="none">
          <AlertTitle>当前选用：{current()?.display_name}</AlertTitle>
          <AlertDescription>
            切换到「硬过滤检查」或「运行选股」即可用该策略评估快照。
          </AlertDescription>
        </Alert>
      </If>
    </View>
  );
}

// ---------------------------------------------------------------------------
// Hard filter check tab
// ---------------------------------------------------------------------------

function CheckRow(props: { check: ScreeningCheckItem }) {
  const check = () => props.check;
  const status = () => CHECK_STATUS[check().status] ?? { label: check().status, tone: "secondary" as BadgeVariant };
  const formatValue = (value: unknown, field?: string): string => {
    if (value === null || value === undefined) return "—";
    if (typeof value === "boolean") return value ? "是" : "否";
    if (Array.isArray(value)) return value.map((item) => String(item)).join("、");
    if (typeof value === "object") return JSON.stringify(value);
    if (typeof value === "number" && Number.isFinite(value)) {
      const key = (field ?? "").toLowerCase();
      if (key.includes("amount") || key.includes("market_cap") || key.includes("total_mv")) return fmtAmount(value);
      if (Math.abs(value) >= 10000) return value.toLocaleString("en-US");
    }
    return String(value);
  };
  const note = () => {
    if (check().missing_reason) {
      const reason = check().missing_reason!;
      return /[\u4e00-\u9fff]/.test(reason) ? reason : `缺少字段 ${fieldLabel(reason)}（${reason}）`;
    }
    return "—";
  };
  return (
    <TableRow>
      <TableCell class="w-[168px] flex-none px-3">
        <Text class="truncate line-clamp-1 text-sm text-foreground">{filterLabel(check().filter)}</Text>
      </TableCell>
      <TableCell class="w-[140px] flex-none px-2">
        <Text class="truncate line-clamp-1 text-xs text-foreground">{fieldLabel(check().field)}</Text>
        <If when={check().source_field && check().source_field !== check().field}>
          <Text class="truncate font-mono text-[10px] text-muted-foreground">来自 {check().source_field}</Text>
        </If>
      </TableCell>
      <TableCell class="w-[112px] flex-none items-end px-2">
        <Text class="truncate font-mono text-xs tabular-nums text-foreground">{formatValue(check().threshold, check().field)}</Text>
      </TableCell>
      <TableCell class="w-[112px] flex-none items-end px-2">
        <Text class="truncate font-mono text-xs tabular-nums text-foreground">{formatValue(check().current_value, check().field)}</Text>
      </TableCell>
      <TableCell class="w-[96px] flex-none px-2">
        <Badge variant={status().tone} presentation="dot">{status().label}</Badge>
      </TableCell>
      <TableCell class="min-w-[120px] flex-1 px-2">
        <Text class="truncate line-clamp-1 text-xs text-muted-foreground">{note()}</Text>
      </TableCell>
    </TableRow>
  );
}

function CheckResultPanel(props: { result: ScreeningCheckResult; onUseSample: () => void; strategyLabel: string }) {
  const result = () => props.result;
  return (
    <View class="gap-2">
      <View class="flex-row flex-wrap items-center justify-between gap-2">
        <View class="flex-row flex-wrap items-center gap-2">
          <Badge variant={result().passed ? "success" : "destructive"} presentation="dot">
            {result().passed ? "全部通过" : "存在未通过条件"}
          </Badge>
          <Text class="text-sm text-muted-foreground">
            {props.strategyLabel} · {MARKET_LABEL[result().market] ?? result().market} · v{result().strategy_version}
          </Text>
        </View>
        <Text class="text-xs text-muted-foreground">来源：{snapshotSourceLabel(result().provenance)}</Text>
      </View>
      <View class="min-w-0 overflow-hidden rounded-(--radius-md) border border-border bg-card">
        <Scroll horizontal class="w-full" role="region" accessibilityLabel="硬过滤横向滚动">
        <Table class="min-w-[748px]" size="sm" accessibilityLabel="硬过滤检查明细">
          <TableHeader>
            <TableRow>
              <TableHead class="w-[168px] flex-none px-3">条件</TableHead>
              <TableHead class="w-[140px] flex-none px-2">字段</TableHead>
              <TableHead class="w-[112px] flex-none items-end px-2">阈值</TableHead>
              <TableHead class="w-[112px] flex-none items-end px-2">当前值</TableHead>
              <TableHead class="w-[96px] flex-none px-2">结果</TableHead>
              <TableHead class="min-w-[120px] flex-1 px-2">说明</TableHead>
            </TableRow>
          </TableHeader>
          <TableBody>
            <Each of={result().checks} key={(item) => item.filter}>
              {(item) => <CheckRow check={item()} />}
            </Each>
          </TableBody>
        </Table>
        </Scroll>
      </View>
      <If when={result().checks.length === 0}>
        <EmptyState
          icon={ListChecks}
          title="该策略没有硬过滤条件"
          description="策略只按因子权重打分，可直接前往「运行选股」。"
        />
      </If>
    </View>
  );
}

function HardFilterTab(props: {
  strategies: ScreeningStrategyInfo[];
  selected: string;
  market: string;
  snapshotText: string;
  onSnapshot: (value: string) => void;
  onUseSample: () => void;
  onMarket: (market: string) => void;
  onSelect: (name: string) => void;
}) {
  const checking = signal(false);
  const error = signal("");
  const result = signal<ScreeningCheckResult | null>(null);
  const items = () => strategiesForMarket(props.strategies, props.market).map((item) => ({ value: item.name, title: item.display_name }));

  const runCheck = async () => {
    if (checking() || !items().some(item => item.value === props.selected)) return;
    const parsed = parseRowsInput(props.snapshotText);
    if (parsed.error) {
      error.set(parsed.error);
      return;
    }
    if (parsed.rows.length !== 1) {
      error.set("硬过滤检查一次只接受一个快照对象（或只含一项的数组）");
      return;
    }
    error.set("");
    checking.set(true);
    try {
      const response = await checkScreeningHardFilters({
        strategy: props.selected || undefined,
        market: props.market,
        snapshot: parsed.rows[0],
      });
      result.set(response);
      toast(response.passed ? "硬过滤全部通过" : "存在未通过的硬过滤条件", {
        kind: response.passed ? "success" : "warning",
      });
    } catch (err) {
      result.set(null);
      error.set(errorMessage(err));
    } finally {
      checking.set(false);
    }
  };

  return (
    <View class="gap-4">
      <View class="gap-3 rounded-(--radius-md) border border-border bg-card p-3">
        <View class="flex-row flex-wrap items-end gap-2">
          <Field class="w-[136px] flex-none">
            <FieldLabel>
              <Text>市场</Text>
            </FieldLabel>
            <Select
              items={MARKET_ITEMS}
              value={props.market}
              onChange={({ value }) => {
                if (value) props.onMarket(value);
              }}
              accessibilityLabel="检查市场"
            />
          </Field>
          <Field class="min-w-[220px] flex-1">
            <FieldLabel>
              <Text>策略</Text>
            </FieldLabel>
            <Select
              items={items()}
              value={props.selected}
              onChange={({ value }) => {
                if (value) props.onSelect(value);
              }}
              accessibilityLabel="检查策略"
            />
          </Field>
          <Button variant="outline" onPress={props.onUseSample} accessibilityLabel="载入示例单只快照">
            <Icon icon={Sparkles} size={16} class="text-current" />
            <Text class="text-sm text-current">载入示例快照</Text>
          </Button>
        </View>
        <Field class="min-w-0" invalid={error().length > 0}>
          <FieldLabel>
            <Text>单只股票快照（JSON，仅支持一个对象）</Text>
          </FieldLabel>
          <Textarea
            value={props.snapshotText}
            onChange={({ value }) => props.onSnapshot(value)}
            placeholder='{"code":"600000","name":"示例股份","amount":100000000,"price":10,"total_mv":10000000000,"pe_ratio":8,"pb_ratio":1,"change_pct":0}'
            accessibilityLabel="单只股票快照 JSON"
            size="sm"
            autoCapitalize="none"
            autoCorrect={false}
            class="max-h-40"
          />
          <FieldDescription>
            字段名与快照结构一致；阈值与当前值会逐条列出，缺字段显示为「缺数据」。
          </FieldDescription>
        </Field>
        <If when={error()}>
          <FieldError>{error()}</FieldError>
        </If>
        <View class="flex-row flex-wrap items-center gap-2">
          <Button onPress={runCheck} loading={checking()} disabled={!props.selected} accessibilityLabel="检查硬过滤条件">
            <Icon icon={Search} size={16} class="text-current" />
            <Text class="text-sm text-current">检查硬过滤</Text>
          </Button>
          <Button variant="ghost" onPress={() => props.onSnapshot("")} accessibilityLabel="清空快照">
            <Text class="text-sm text-current">清空</Text>
          </Button>
        </View>
      </View>

      <If when={result()}>
        <CheckResultPanel
          result={result()!}
          onUseSample={props.onUseSample}
          strategyLabel={strategyName(props.strategies, result()!.strategy)}
        />
      </If>
      <If when={!result() && !error()}>
        <EmptyState
          icon={ListChecks}
          title="尚未执行硬过滤检查"
          description="粘贴一只股票的快照，或载入示例快照，查看每条硬过滤条件的阈值、当前值与结果。"
        />
      </If>
    </View>
  );
}

// ---------------------------------------------------------------------------
// Run tab
// ---------------------------------------------------------------------------

function RiskBadge(props: { level: string }) {
  const tone = (): BadgeVariant => {
    if (props.level === "high") return "destructive";
    if (props.level === "medium") return "warning";
    if (props.level === "low") return "success";
    return "secondary";
  };
  return <Badge variant={tone()}>{RISK_LEVEL_LABEL[props.level] ?? (props.level || "待评估")}</Badge>;
}

function PickRow(props: { pick: ScreeningPick; expanded: boolean; onToggle: () => void }) {
  const pick = () => props.pick;
  const factors = () => Object.entries(pick().factor_scores);
  const flags = () => [...pick().risk_flags, ...pick().portfolio_flags];
  return (
    <View class="border-b border-border last:border-b-0">
      <View class="flex-row flex-wrap items-center gap-3 px-3 py-2.5">
        <View class="w-7 flex-none items-center">
          <Text class="font-mono text-sm font-semibold tabular-nums text-foreground">{pick().rank}</Text>
        </View>
        <View class="min-w-[132px] flex-1 gap-0.5">
          <Text class="truncate text-sm font-medium text-foreground">{pick().name || pick().code}</Text>
          <Text class="truncate font-mono text-xs text-muted-foreground">
            {pick().code}
            {pick().industry ? ` · ${pick().industry}` : ""}
          </Text>
        </View>
        <View class="w-[88px] flex-none items-end">
          <Text class="font-mono text-sm tabular-nums text-foreground">{fmtPrice(pick().price)}</Text>
          <SignedNumber value={pick().change_pct} percent={true} />
        </View>
        <View class="w-[72px] flex-none items-end gap-0.5">
          <Text class="font-mono text-base font-semibold tabular-nums text-foreground">{fmtScore(pick().final_score)}</Text>
          <Text class="text-xs text-muted-foreground">最终分</Text>
        </View>
        <View class="w-[72px] flex-none items-end gap-0.5">
          <Text class="font-mono text-sm tabular-nums text-muted-foreground">{fmtScore(pick().screen_score)}</Text>
          <Text class="text-xs text-muted-foreground">因子分</Text>
        </View>
        <View class="w-[84px] flex-none items-start">
          <RiskBadge level={pick().risk_level} />
        </View>
        <Button
          variant="ghost"
          size="xs"
          onPress={props.onToggle}
          expanded={props.expanded}
          expandable
          accessibilityLabel={`${props.expanded ? "收起" : "展开"} ${pick().code} 选股依据`}
        >
          <Text class="text-xs text-current">{props.expanded ? "收起" : "依据"}</Text>
        </Button>
      </View>
      <If when={props.expanded}>
        <View class="gap-3 bg-muted/50 px-3 py-3">
          <View class="flex-row flex-wrap gap-3">
            <MetricCell label="成交额" value={fmtAmount(pick().amount)} />
            <MetricCell label="总市值" value={fmtAmount(pick().total_mv)} />
            <MetricCell label="换手率" value={pick().turnover_rate === null ? "—" : `${fmtMultiple(pick().turnover_rate)}%`} />
            <MetricCell label="量比" value={fmtMultiple(pick().volume_ratio)} />
            <MetricCell label="PE" value={fmtMultiple(pick().pe_ratio)} />
            <MetricCell label="PB" value={fmtMultiple(pick().pb_ratio)} />
          </View>
          <If when={factors().length > 0}>
            <View class="gap-1.5">
              <Text class="text-xs font-medium text-muted-foreground">因子得分</Text>
              <View class="flex-row flex-wrap items-center gap-1.5">
                <Each of={factors()} key={(pair) => pair[0]}>
                  {(pair) => (
                    <Badge variant="secondary">
                      {FACTOR_LABEL[pair()[0]] ?? pair()[0]} {fmtScore(pair()[1])}
                    </Badge>
                  )}
                </Each>
              </View>
            </View>
          </If>
          <If when={pick().ranking_reason}>
            <View class="gap-0.5">
              <Text class="text-xs font-medium text-muted-foreground">排序依据</Text>
              <Text class="text-sm leading-5 text-foreground">{pick().ranking_reason}</Text>
            </View>
          </If>
          <If when={pick().risk_summary}>
            <View class="gap-0.5">
              <Text class="text-xs font-medium text-muted-foreground">风险摘要</Text>
              <Text class="text-sm leading-5 text-foreground">{pick().risk_summary}</Text>
            </View>
          </If>
          <If when={flags().length > 0}>
            <View class="flex-row flex-wrap items-center gap-1.5">
              <Text class="text-xs font-medium text-muted-foreground">风险/组合标记</Text>
              <Each of={flags()} key={(flag) => flag}>
                {(flag) => <Badge variant="warning">{flag()}</Badge>}
              </Each>
            </View>
          </If>
        </View>
      </If>
    </View>
  );
}

function ResultSummary(props: { result: ScreeningResult; strategyLabel?: string }) {
  const result = () => props.result;
  const weights = () => result().effective_factor_weights;
  const total = () => factorTotal(weights());
  const issues = () => [...result().degradation, ...result().source_errors];
  const rawOpen = signal<string[]>([]);
  return (
    <View class="gap-3">
      <View class="flex-row flex-wrap gap-3">
        <StatTile label="快照数量" value={String(result().snapshot_count)} icon={Braces} hint="传入的行数" />
        <StatTile label="过滤后" value={String(result().after_filter_count)} icon={ListFilter} hint="通过硬过滤" />
        <StatTile label="候选结果" value={String(result().picks.length)} icon={ChartColumn} hint="最终输出" tone="success" />
        <StatTile
          label="排序方式"
          value={result().llm_ranked ? "LLM 重排" : "规则权重"}
          icon={Sparkles}
          hint={result().llm_ranked ? "LLM 综合排序" : "按策略因子权重加权"}
        />
      </View>
      <View class="flex-row flex-wrap items-center gap-2">
        <Badge variant="info">{props.strategyLabel || result().strategy}</Badge>
        <Badge variant="secondary">{MARKET_LABEL[result().market] ?? result().market}</Badge>
        <Badge variant="secondary">v{result().strategy_version}</Badge>
        <Badge variant={result().risk_enabled ? "success" : "secondary"} presentation="dot">
          风险覆盖 {result().risk_enabled ? "开" : "关"}
        </Badge>
        <Badge variant={result().portfolio_diversity_enabled ? "success" : "secondary"} presentation="dot">
          组合分散 {result().portfolio_diversity_enabled ? "开" : "关"}
        </Badge>
        <Badge variant="secondary">来源 {snapshotSourceLabel(result().snapshot_source)}</Badge>
        <If when={result().run_id}>
          <Text class="font-mono text-xs text-muted-foreground">运行 {result().run_id}</Text>
        </If>
      </View>
      <View class="flex-row flex-wrap items-center gap-1.5">
        <Text class="text-xs font-medium text-muted-foreground">生效权重</Text>
        <Each of={weights()} key={(pair) => pair[0]}>
          {(pair) => (
            <Badge variant="secondary">
              {FACTOR_LABEL[pair()[0]] ?? pair()[0]}{" "}
              {total() > 0 ? `${((pair()[1] / total()) * 100).toFixed(0)}%` : "—"}
            </Badge>
          )}
        </Each>
      </View>
      <If when={issues().length > 0}>
        <View class="gap-2">
          <Alert variant="warning" icon="info">
            <AlertTitle>降级与数据源提示</AlertTitle>
            <AlertDescription>{degradationLabel(issues())}</AlertDescription>
          </Alert>
          <Accordion value={rawOpen()} onChange={({ value }) => rawOpen.set(value)}>
            <AccordionItem value="result-issues">
              <AccordionTrigger>技术详情</AccordionTrigger>
              <AccordionPanel>
                <Text class="select-text font-mono text-xs text-muted-foreground">{issues().join("\n")}</Text>
              </AccordionPanel>
            </AccordionItem>
          </Accordion>
        </View>
      </If>
    </View>
  );
}

function RunTab(props: {
  strategies: ScreeningStrategyInfo[];
  selected: string;
  market: string;
  rowsText: string;
  maxResults: number | null;
  riskEnabled: boolean;
  portfolioEnabled: boolean;
  onRows: (value: string) => void;
  onMaxResults: (value: number | null) => void;
  onRisk: (value: boolean) => void;
  onPortfolio: (value: boolean) => void;
  onUseSample: () => void;
  onMarket: (market: string) => void;
  onSelect: (name: string) => void;
  runId: string;
  result: ScreeningResult | null;
  onResult: (result: ScreeningResult | null) => void;
  onHistoryRefresh: () => void;
}) {
  const running = signal(false);
  const error = signal("");
  const localResult = () => props.result?.run_id === props.runId ? props.result : null;
  const stored = resource(
    () => props.runId && !localResult() ? props.runId : null,
    async (runId, { signal: abort }) => runId ? fetchScreeningRun(runId, abort) : null,
  );
  // Resource data may be retained during a key change. Never show A under B's
  // address, nor relabel a stored result with the current form configuration.
  const storedRun = () => stored()?.run_id === props.runId && !stored.error() ? stored() : null;
  const result = () => localResult() ?? storedRun()?.result ?? null;
  const expanded = signal<string | null>(null);
  const items = () => strategiesForMarket(props.strategies, props.market).map((item) => ({ value: item.name, title: item.display_name }));
  // An explicit POST may finish after Back/Forward or leaving the page. Its
  // persisted run still exists, but must not overwrite the newer view intent.
  let runIntent = 0;
  effect(() => { routeUrl(); runIntent += 1; });
  cleanup(() => { runIntent += 1; });

  const run = async () => {
    if (running() || !items().some(item => item.value === props.selected)) return;
    const parsed = parseRowsInput(props.rowsText);
    if (parsed.error) {
      error.set(parsed.error);
      return;
    }
    error.set("");
    running.set(true);
    const intent = runIntent;
    try {
      const response = await runScreening({
        strategy: props.selected,
        market: props.market,
        max_results: props.maxResults ?? undefined,
        rows: parsed.rows,
        risk_enabled: props.riskEnabled,
        portfolio_diversity_enabled: props.portfolioEnabled,
      });
      props.onHistoryRefresh();
      if (intent !== runIntent) return;
      props.onResult(response);
      toast(`选股完成：${response.picks.length} 个候选`, { kind: "success" });
    } catch (err) {
      if (intent !== runIntent) return;
      props.onResult(null);
      error.set(errorMessage(err));
    } finally {
      running.set(false);
    }
  };

  const rows = () => result()?.picks ?? [];

  return (
    <View class="gap-4">
      <View class="gap-3 rounded-(--radius-md) border border-border bg-card p-3">
        <View class="flex-row flex-wrap items-end gap-2">
          <Field class="w-[136px] flex-none">
            <FieldLabel>
              <Text>市场</Text>
            </FieldLabel>
            <Select
              items={MARKET_ITEMS}
              value={props.market}
              onChange={({ value }) => {
                if (value) props.onMarket(value);
              }}
              accessibilityLabel="选股市场"
            />
          </Field>
          <Field class="min-w-[200px] flex-1">
            <FieldLabel>
              <Text>策略</Text>
            </FieldLabel>
            <Select
              items={items()}
              value={props.selected}
              onChange={({ value }) => {
                if (value) props.onSelect(value);
              }}
              accessibilityLabel="选股策略"
            />
          </Field>
          <Field class="w-[152px] flex-none">
            <FieldLabel>
              <Text>输出上限</Text>
            </FieldLabel>
            <NumberInput
              value={props.maxResults}
              onChange={({ value }) => props.onMaxResults(value)}
              min={1}
              max={50}
              step={1}
              placeholder="默认"
              accessibilityLabel="输出上限"
            />
          </Field>
        </View>

        <Field class="min-w-0" invalid={error().length > 0}>
          <FieldLabel>
            <Text>快照数组（JSON）</Text>
          </FieldLabel>
          <Textarea
            value={props.rowsText}
            onChange={({ value }) => props.onRows(value)}
            placeholder='[{"code":"600000","name":"示例股份","price":10,"amount":100000000,"total_mv":10000000000,"pe_ratio":8,"pb_ratio":1,"change_pct":0}]'
            accessibilityLabel="快照数组 JSON"
            size="sm"
            autoCapitalize="none"
            autoCorrect={false}
            class="max-h-48"
          />
          <FieldDescription>
            每一行是一只股票的行情+基本面快照；字段名与策略「快照字段」一致。
          </FieldDescription>
        </Field>

        <View class="flex-row flex-wrap items-center gap-x-5 gap-y-2">
          <View class="flex-row items-center gap-2">
            <Switch
              checked={props.riskEnabled}
              onChange={({ checked }) => props.onRisk(checked)}
              accessibilityLabel="启用风险覆盖"
            >
              <Text class="text-sm text-foreground">风险覆盖</Text>
            </Switch>
          </View>
          <View class="flex-row items-center gap-2">
            <Switch
              checked={props.portfolioEnabled}
              onChange={({ checked }) => props.onPortfolio(checked)}
              accessibilityLabel="启用组合分散"
            >
              <Text class="text-sm text-foreground">组合分散（A 股）</Text>
            </Switch>
          </View>
          <Button variant="outline" onPress={props.onUseSample} accessibilityLabel="载入示例快照">
            <Icon icon={Sparkles} size={16} class="text-current" />
            <Text class="text-sm text-current">载入示例快照</Text>
          </Button>
          <Button variant="ghost" onPress={() => props.onRows("")} accessibilityLabel="清空选股快照">
            <Text class="text-sm text-current">清空</Text>
          </Button>
        </View>

        <If when={error()}>
          <FieldError>{error()}</FieldError>
        </If>

        <View class="flex-row flex-wrap items-center gap-2">
          <Button onPress={run} loading={running()} disabled={!props.selected} accessibilityLabel="运行选股">
            <Icon icon={Play} size={16} class="text-current" />
            <Text class="text-sm text-current">运行选股</Text>
          </Button>
        </View>
      </View>

      <If when={result()}>
        <ResultSummary result={result()!} strategyLabel={strategyName(props.strategies, result()!.strategy)} />
        <If when={rows().length === 0}>
          <EmptyState
            icon={CircleAlert}
            title="没有候选通过筛选"
            description="快照全部被硬过滤淘汰，或输出上限过小。检查快照字段与策略阈值后再试。"
          />
        </If>
        <If when={rows().length > 0}>
          <View class="overflow-hidden rounded-(--radius-md) border border-border bg-card">
            <Each of={rows()} key={(pick) => pick.code}>
              {(pick) => (
                <PickRow
                  pick={pick()}
                  expanded={expanded() === pick().code}
                  onToggle={() => expanded.set(expanded() === pick().code ? null : pick().code)}
                />
              )}
            </Each>
          </View>
        </If>
      </If>
      <If when={props.runId && !localResult()}>
        <If when={stored.error()}>
          <If when={isServiceUnavailable(stored.error())}>
            <DisabledAlert title="选股历史不可用" onRetry={() => stored.refetch()} />
          </If>
          <If when={!isServiceUnavailable(stored.error())}>
            <ErrorAlert title="无法加载运行详情" error={stored.error()} onRetry={() => stored.refetch()} />
          </If>
        </If>
        <If when={stored.loading() && !storedRun()}>
          <LoadingCard rows={3} label="正在加载运行详情" />
        </If>
        <If when={storedRun() && !storedRun()!.result}>
          <EmptyState icon={CircleAlert} title="该运行没有保存结果" description="数据库中的结果字段为空或无法解析。" />
        </If>
      </If>
      <If when={!props.runId && !result() && !error()}>
        <EmptyState
          icon={ChartColumn}
          title="尚未运行选股"
          description="选择策略与市场，粘贴快照数组或载入示例快照，运行后在这里查看排名、因子得分与风险标签。"
        />
      </If>
    </View>
  );
}

// ---------------------------------------------------------------------------
// History tab
// ---------------------------------------------------------------------------

function hotspotName(item: Record<string, unknown>): string {
  for (const key of ["name", "topic", "title", "code", "symbol"]) {
    const value = item[key];
    if (typeof value === "string" && value.trim()) return value;
  }
  return "热点";
}

function hotspotScore(item: Record<string, unknown>): number | null {
  for (const key of ["score", "heat"]) {
    const value = Number(item[key]);
    if (Number.isFinite(value)) return value;
  }
  return null;
}

function hotspotNote(item: Record<string, unknown>): string {
  const topic = typeof item.topic === "string" && item.topic !== hotspotName(item) ? `主题 ${item.topic}` : "";
  const reason = typeof item.reason === "string" ? item.reason : "";
  const change = typeof item.change_pct === "number" ? `涨跌 ${fmtPct(item.change_pct)}` : "";
  return [topic, change, reason].filter(Boolean).join(" · ");
}

function hotspotSummary(item: Record<string, unknown>): string {
  const keys = ["rank", "code", "symbol", "name", "score", "heat", "change_pct", "reason", "topic", "title"];
  const parts: string[] = [];
  for (const key of keys) {
    const value = item[key];
    if (typeof value === "string" || typeof value === "number") parts.push(`${key}: ${value}`);
  }
  if (parts.length > 0) return parts.join(" · ");
  return Object.entries(item)
    .filter(([, value]) => typeof value === "string" || typeof value === "number" || typeof value === "boolean")
    .slice(0, 5)
    .map(([key, value]) => `${key}: ${value}`)
    .join(" · ") || JSON.stringify(item);
}

function HistoryTab(props: {
  runs: ScreeningRunSummary[];
  loading: boolean;
  error: unknown;
  selectedRunId: string;
  onSelect: (runId: string) => void;
  onRefresh: () => void;
  strategies: ScreeningStrategyInfo[];
}) {
  const detail = resource(
    () => props.selectedRunId || null,
    async (runId, { signal: abort }) => (runId ? fetchScreeningRun(runId, abort) : null),
  );
  const expanded = signal<string | null>(null);
  const actionTopN = signal<number | null>(5);
  const actionBusy = signal<"analyze" | "promote" | "">("");
  const actionError = signal("");
  const analyzeResult = signal<ScreeningAnalyzeTopResult | null>(null);
  const promoteResult = signal<ScreeningPromoteResult | null>(null);

  const doAnalyzeTop = async () => {
    if (actionBusy()) return;
    const runId = props.selectedRunId;
    if (!runId) return;
    actionBusy.set("analyze");
    actionError.set("");
    analyzeResult.set(null);
    promoteResult.set(null);
    try {
      const topN = actionTopN();
      const result = await analyzeScreeningTop(runId, {
        report_type: "detailed",
        ...(topN !== null && topN > 0 ? { top_n: topN } : {}),
      });
      analyzeResult.set(result);
      toast("已提交前 N 名分析", {
        kind: "success",
        description: result.message || `已提交 ${result.analyzed?.length ?? result.requested ?? 0} 个`,
      });
    } catch (err) {
      const message = isServiceUnavailable(err) ? "分析服务暂时不可用" : errorMessage(err);
      actionError.set(message);
      toast("提交分析失败", { kind: "error", description: message });
    } finally {
      actionBusy.set("");
    }
  };

  const doPromote = async () => {
    if (actionBusy()) return;
    const runId = props.selectedRunId;
    if (!runId) return;
    actionBusy.set("promote");
    actionError.set("");
    analyzeResult.set(null);
    promoteResult.set(null);
    try {
      const topN = actionTopN();
      const result = await promoteScreeningRun(runId, topN !== null && topN > 0 ? { top_n: topN } : {});
      promoteResult.set(result);
      toast("已加入自选", {
        kind: "success",
        description: `新增 ${result.added_count} 个，跳过 ${result.skipped_count ?? 0} 个`,
      });
    } catch (err) {
      const message = isServiceUnavailable(err) ? "自选服务暂时不可用" : errorMessage(err);
      actionError.set(message);
      toast("加入自选失败", { kind: "error", description: message });
    } finally {
      actionBusy.set("");
    }
  };

  return (
    <View class="flex-row flex-wrap gap-4">
      <View class="min-w-[280px] flex-1 gap-2">
        <SectionHeading
          title="历史运行"
          meta={`${props.runs.length} 条`}
          action={
            <Button
              variant="outline"
              size="sm"
              onPress={props.onRefresh}
              loading={props.loading}
              accessibilityLabel="刷新选股历史"
            >
              <Icon icon={RefreshCw} size={14} class="text-current" />
              <Text class="text-sm text-current">刷新</Text>
            </Button>
          }
        />
        <If when={props.error}>
          <If when={isServiceUnavailable(props.error)}>
            <DisabledAlert title="选股历史不可用" onRetry={props.onRefresh} />
          </If>
          <If when={!isServiceUnavailable(props.error)}>
            <ErrorAlert title="无法加载选股历史" error={props.error} onRetry={props.onRefresh} />
          </If>
        </If>
        <If when={props.loading && props.runs.length === 0 && !props.error}>
          <LoadingCard rows={3} label="正在加载选股历史" />
        </If>
        <If when={!props.loading && props.runs.length === 0 && !props.error}>
          <EmptyState
            icon={History}
            title="暂无选股历史"
            description="运行一次选股后，结果会自动保存到这里。"
          />
        </If>
        <If when={props.runs.length > 0}>
          <View class="overflow-hidden rounded-(--radius-md) border border-border bg-card">
            <Each of={props.runs} key={(run) => run.run_id}>
              {(run) => {
                const active = () => run().run_id === props.selectedRunId;
                return (
                  <View class={`flex-row items-center gap-2 border-b border-border px-3 py-2 last:border-b-0 ${active() ? "bg-accent" : ""}`}>
                    <View class="min-w-0 flex-1 gap-0.5">
                      <View class="flex-row flex-wrap items-center justify-between gap-2">
                        <Text class="truncate text-sm font-medium text-foreground">
                          {strategyName(props.strategies, run().strategy)}
                        </Text>
                        <Text class="shrink-0 font-mono text-xs tabular-nums text-muted-foreground">
                          {fmtDateTime(run().created_at)}
                        </Text>
                      </View>
                      <View class="flex-row flex-wrap items-center gap-1.5">
                        <Badge variant="secondary">{MARKET_LABEL[run().market] ?? run().market}</Badge>
                        <Text class="min-w-0 flex-1 truncate font-mono text-xs text-muted-foreground">
                          {run().run_id}
                        </Text>
                      </View>
                    </View>
                    <View class="items-end gap-0.5">
                      <Text class="font-mono text-sm tabular-nums text-foreground">{run().candidate_count}</Text>
                      <Text class="text-xs text-muted-foreground">候选</Text>
                      <Text class="text-xs text-muted-foreground">
                        {run().after_filter_count ?? "—"}/{run().snapshot_count ?? "—"} 通过
                      </Text>
                    </View>
                    <Button
                      variant="ghost"
                      size="xs"
                      onPress={() => props.onSelect(run().run_id)}
                      accessibilityLabel={`查看选股运行 ${run().run_id}`}
                    >
                      <Text class="text-xs text-current">查看</Text>
                    </Button>
                  </View>
                );
              }}
            </Each>
          </View>
        </If>
      </View>

      <View class="min-w-[320px] flex-[1.4] gap-2">
        <SectionHeading
          title="运行详情"
          meta={props.selectedRunId || "未选择"}
          badge={
            <Badge variant="secondary" presentation="dot">
              本地持久化
            </Badge>
          }
        />
        <If when={!props.selectedRunId}>
          <EmptyState icon={History} title="选择一条历史运行" description="左侧选择一次运行，查看完整候选与因子明细。" />
        </If>
        <If when={props.selectedRunId}>
          <If when={detail.error()}>
            <If when={isServiceUnavailable(detail.error())}>
              <DisabledAlert title="选股历史不可用" onRetry={() => detail.refetch()} />
            </If>
            <If when={!isServiceUnavailable(detail.error())}>
              <ErrorAlert title="无法加载运行详情" error={detail.error()} onRetry={() => detail.refetch()} />
            </If>
          </If>
          <If when={detail.loading() && !detail()}>
            <LoadingCard rows={3} label="正在加载运行详情" />
          </If>
          <If when={detail() && !detail.error()}>
            <If when={detail()?.result}>
              <ResultSummary result={detail()!.result!} strategyLabel={strategyName(props.strategies, detail()!.result!.strategy)} />
              <View class="overflow-hidden rounded-(--radius-md) border border-border bg-card">
                <Each of={detail()!.result!.picks} key={(pick) => pick.code}>
                  {(pick) => (
                    <PickRow
                      pick={pick()}
                      expanded={expanded() === pick().code}
                      onToggle={() => expanded.set(expanded() === pick().code ? null : pick().code)}
                    />
                  )}
                </Each>
              </View>
            </If>
            <If when={!detail()?.result}>
              <EmptyState icon={CircleAlert} title="该运行没有保存结果" description="数据库中的结果字段为空或无法解析。" />
            </If>
            <View class="gap-2 rounded-(--radius-md) border border-border bg-card p-3">
              <Text class="text-sm font-medium text-foreground">后续动作</Text>
              <View class="flex-row flex-wrap items-end gap-2">
                <Field class="w-[140px]">
                  <FieldLabel><Text>前 N 名</Text></FieldLabel>
                  <NumberInput
                    value={actionTopN()}
                    onChange={({ value }) => actionTopN.set(value)}
                    min={1}
                    max={50}
                    accessibilityLabel="后续动作前 N 名"
                  />
                </Field>
                <Button
                  variant="outline"
                  size="sm"
                  loading={actionBusy() === "analyze"}
                  disabled={actionBusy() !== ""}
                  onPress={doAnalyzeTop}
                  accessibilityLabel="分析前 N 名"
                >
                  <Text class="text-sm text-current">分析前 N 名</Text>
                </Button>
                <Button
                  variant="outline"
                  size="sm"
                  loading={actionBusy() === "promote"}
                  disabled={actionBusy() !== ""}
                  onPress={doPromote}
                  accessibilityLabel="前 N 名加入自选"
                >
                  <Text class="text-sm text-current">加入自选</Text>
                </Button>
              </View>
              <If when={actionError()}>
                <Text class="text-xs text-destructive">{actionError()}</Text>
              </If>
              <If when={analyzeResult()}>
                <View class="gap-1">
                  <Text class="text-xs text-foreground">
                    已提交 {analyzeResult()!.analyzed?.length ?? analyzeResult()!.requested ?? 0} 个分析任务
                    {analyzeResult()!.message ? ` · ${analyzeResult()!.message}` : ""}
                  </Text>
                  <Each of={analyzeResult()!.analyzed ?? []} key={(item, index) => `${index}-${item.code}`}>
                    {(item) => (
                      <Text class="text-xs text-muted-foreground">
                        · {item().code} {item().name || ""} · {item().status || "pending"} · {item().task_id || "—"}
                      </Text>
                    )}
                  </Each>
                </View>
              </If>
              <If when={promoteResult()}>
                <Text class="text-xs text-foreground">
                  新增 {promoteResult()!.added_count} 个，跳过 {promoteResult()!.skipped_count ?? 0} 个
                  {promoteResult()!.watchlist_count !== undefined ? `，自选总数 ${promoteResult()!.watchlist_count}` : ""}
                </Text>
              </If>
            </View>
          </If>
        </If>
      </View>
    </View>
  );
}

// ---------------------------------------------------------------------------
// Saved views panel
// ---------------------------------------------------------------------------

function SavedViewsPanel(props: {
  views: ScreeningSavedView[];
  loading: boolean;
  error: unknown;
  onRefresh: () => void;
  onSave: (name: string) => Promise<void>;
  onLoad: (view: ScreeningSavedView) => void;
  onDelete: (view: ScreeningSavedView) => Promise<void>;
  strategyLabel: (name: string) => string;
}) {
  const name = signal("");
  const error = signal("");
  const saving = signal(false);
  const deleting = signal("");
  const pendingDelete = signal<ScreeningSavedView | null>(null);
  const open = signal(false);

  const save = async () => {
    const trimmed = name().trim();
    if (!trimmed) {
      error.set("请输入视图名称");
      return;
    }
    if (saving()) return;
    error.set("");
    saving.set(true);
    try {
      await props.onSave(trimmed);
      name.set("");
    } catch (err) {
      const status = typeof err === "object" && err !== null ? (err as { status?: number }).status : undefined;
      if (status === 409) {
        error.set("已存在同名视图，请更换名称后重试");
      } else {
        error.set(errorMessage(err));
      }
    } finally {
      saving.set(false);
    }
  };

  const confirmDelete = async () => {
    const view = pendingDelete();
    if (!view || deleting()) return;
    error.set("");
    deleting.set(String(view.id));
    try {
      await props.onDelete(view);
      pendingDelete.set(null);
    } catch (err) {
      error.set(errorMessage(err));
    } finally {
      deleting.set("");
    }
  };

  const deleteBusy = () => pendingDelete() !== null && deleting() === String(pendingDelete()?.id);

  return (
    <View class="gap-2 rounded-(--radius-md) border border-border bg-card p-3">
      <View class="flex-row flex-wrap items-center gap-2">
        <Button
          variant="ghost"
          size="sm"
          onPress={() => open.set(!open())}
          expanded={open()}
          expandable
          accessibilityLabel={open() ? "收起保存的视图" : "展开保存的视图"}
        >
          <Icon icon={Bookmark} size={14} class="text-current" />
          <Text class="text-sm text-current">保存的视图</Text>
          <If when={props.views.length > 0}>
            <Badge variant="secondary">{props.views.length}</Badge>
          </If>
          <Icon icon={ChevronDown} size={14} class={`text-current ${open() ? "rotate-180" : ""}`} />
        </Button>
        <Text class="min-w-0 flex-1 truncate text-xs text-muted-foreground">
          视图仅保存策略与参数，载入后需重新运行选股。
        </Text>
      </View>
      <If when={open()}>
        <View class="gap-2">
      <View class="flex-row flex-wrap items-end gap-2">
        <Field class="min-w-[200px] flex-1">
          <FieldLabel>
            <Text>视图名称</Text>
          </FieldLabel>
          <Input
            value={name()}
            onChange={({ value }) => {
              name.set(value);
              if (error()) error.set("");
            }}
            placeholder="输入视图名称（仅保存策略与参数）"
            accessibilityLabel="视图名称"
          />
        </Field>
        <Button variant="outline" size="sm" onPress={save} loading={saving()} accessibilityLabel="保存当前视图">
          <Icon icon={Bookmark} size={14} class="text-current" />
          <Text class="text-sm text-current">保存视图</Text>
        </Button>
        <Button
          variant="ghost"
          size="sm"
          iconOnly
          onPress={props.onRefresh}
          loading={props.loading}
          accessibilityLabel="刷新保存视图"
        >
          <Icon icon={RefreshCw} size={14} class="text-current" />
        </Button>
      </View>
      <If when={props.error}>
        <Text class="text-xs text-destructive">保存视图加载失败：{errorMessage(props.error)}</Text>
      </If>
      <If when={error()}>
        <FieldError>{error()}</FieldError>
      </If>
      <If when={props.loading && props.views.length === 0}>
        <LoadingCard rows={1} label="正在加载保存视图" />
      </If>
      <If when={!props.loading && !props.error && props.views.length === 0}>
        <Text class="text-xs text-muted-foreground">暂无保存视图。视图仅保存策略与参数，载入后需重新运行选股。</Text>
      </If>
      <If when={props.views.length > 0}>
        <View class="flex-row flex-wrap items-center gap-2">
          <Each of={props.views} key={(view) => String(view.id)}>
            {(view) => (
              <View class="min-w-0 flex-row items-center gap-1.5 rounded-(--radius-sm) border border-border bg-background px-2 py-1">
                <Text class="max-w-[180px] truncate line-clamp-1 text-xs font-medium text-foreground">
                  {view().name}
                </Text>
                <Badge variant="secondary">
                  {props.strategyLabel(view().strategy)} · {MARKET_LABEL[view().market] ?? view().market}
                </Badge>
                <Button
                  variant="outline"
                  size="xs"
                  onPress={() => props.onLoad(view())}
                  accessibilityLabel={`载入视图 ${view().name}`}
                >
                  <Text class="text-xs text-current">载入</Text>
                </Button>
                <Button
                  variant="ghost"
                  size="xs"
                  iconOnly
                  onPress={() => pendingDelete.set(view())}
                  accessibilityLabel={`删除视图 ${view().name}`}
                >
                  <Icon icon={Trash2} size={12} class="text-destructive" />
                </Button>
              </View>
            )}
          </Each>
        </View>
      </If>
        </View>
      </If>

      <AlertDialog
        open={pendingDelete() !== null}
        onOpenChange={({ open, reason }) => {
          if (!open && reason !== "select") pendingDelete.set(null);
        }}
      >
        <AlertDialogContent size="sm">
          <AlertDialogHeader>
            <AlertDialogTitle>删除这个保存视图？</AlertDialogTitle>
            <AlertDialogDescription>
              将删除「{pendingDelete()?.name ?? ""}」，删除后不可恢复。
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel accessibilityLabel="取消删除视图">
              <Text class="text-sm text-current">取消</Text>
            </AlertDialogCancel>
            <AlertDialogAction
              variant="destructive"
              accessibilityLabel="确认删除视图"
              onPress={confirmDelete}
              loading={deleteBusy()}
              disabled={deleteBusy()}
            >
              <Icon icon={Trash2} size={14} class="text-current" />
              <Text class="text-sm text-current">删除</Text>
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </View>
  );
}

// ---------------------------------------------------------------------------
// Page
// ---------------------------------------------------------------------------

export function ScreenerPage() {
  const applied = signal(decodeScreenerQuery(routeUrl()));
  const tab = () => applied().tab;
  const market = () => applied().market;
  const selectedRunId = () => applied().run_id;
  const maxResults = () => applied().max_results;
  const riskEnabled = () => applied().risk_enabled;
  const portfolioEnabled = () => applied().portfolio_enabled;
  const hotspotProvider = () => applied().hotspot_provider;
  const hotspotTop = () => applied().hotspot_top;
  const historyTick = signal(0);
  // Snapshots and mutation/action drafts deliberately remain local.
  const snapshotText = signal(JSON.stringify(SAMPLE_SNAPSHOT, null, 2));
  const rowsText = signal(JSON.stringify(SAMPLE_ROWS, null, 2));
  const lastResult = signal<ScreeningResult | null>(null);
  const hotspotProviderInput = signal(hotspotProvider());
  const hotspotTick = signal(0);
  const statusOpen = signal<string[]>([]);
  let hotspotTimer: ReturnType<typeof setTimeout> | undefined;
  const cancelHotspot = () => {
    if (hotspotTimer !== undefined) clearTimeout(hotspotTimer);
    hotspotTimer = undefined;
  };
  cleanup(cancelHotspot);
  let locallyAppliedQuery: string | undefined;
  const queryText = (address: string) => address.split("#", 1)[0].split("?")[1] ?? "";
  effect(() => {
    const address = routeUrl();
    const next = decodeScreenerQuery(address);
    const localApply = locallyAppliedQuery !== undefined && queryText(address) === locallyAppliedQuery;
    locallyAppliedQuery = undefined;
    // Local configuration changes must not leak or erase a pending provider
    // draft. Browser/host history always wins and cancels its stale timer.
    if (!localApply || hotspotTimer === undefined) {
      cancelHotspot();
      hotspotProviderInput.set(next.hotspot_provider);
    }
    if (!localApply) lastResult.set(null);
    applied.set(next);
  });
  const applyQuery = (next: ScreenerQuery) => {
    if (next.run_id !== applied().run_id) lastResult.set(null);
    const available = strategiesForMarket(strategies(), next.market);
    const strategy = next.strategy && !available.some(item => item.name === next.strategy)
      ? defaultStrategy(available, next.market) : next.strategy;
    const query = encodeScreenerQuery({ ...next, strategy });
    locallyAppliedQuery = query !== queryText(routeUrl()) ? query : undefined;
    navigateQuery(query);
  };
  const configure = (patch: Partial<ScreenerQuery>) => {
    lastResult.set(null);
    applyQuery({ ...applied(), ...patch, run_id: "" });
  };
  const commitHotspot = () => {
    cancelHotspot();
    applyQuery({ ...applied(), hotspot_provider: hotspotProviderInput().trim() });
    hotspotTick.set(hotspotTick() + 1);
  };
  const onHotspotProviderInput = (value: string) => {
    hotspotProviderInput.set(value);
    cancelHotspot();
    hotspotTimer = setTimeout(commitHotspot, 350);
  };

  const catalog = resource(async ({ signal: abort }) => fetchScreeningStrategies(abort));
  const screeningStatus = resource(async ({ signal: abort }) => fetchScreeningStatus(abort));
  const hotspots = resource(
    () => `${hotspotProvider().trim()}|${hotspotTop() ?? ""}|${hotspotTick()}`,
    async (_key, { signal: abort }) =>
      fetchScreeningHotspots(
        {
          ...(hotspotProvider().trim() ? { provider: hotspotProvider().trim() } : {}),
          ...(hotspotTop() !== null && hotspotTop()! > 0 ? { top: hotspotTop()! } : {}),
        },
        abort,
      ),
  );
  const savedViews = resource(async ({ signal: abort }) => fetchScreeningViews(abort));
  // The history API supports a fixed limit, not strategy/market/date filters.
  const history = resource(historyTick, async (_key, { signal: abort }) => fetchScreeningHistory({ limit: 20 }, abort));

  const strategies = (): ScreeningStrategyInfo[] => catalog()?.strategies ?? [];
  const runs = (): ScreeningRunSummary[] => history()?.runs ?? [];
  const views = (): ScreeningSavedView[] => savedViews()?.views ?? [];
  /** Membership and scope are checked even on direct links and catalogue refresh. */
  const activeStrategy = (): string => {
    const available = strategiesForMarket(strategies(), market());
    return available.some(item => item.name === applied().strategy)
      ? applied().strategy : defaultStrategy(available, market());
  };

  const changeMarket = (next: string) => {
    if (!MARKET_ITEMS.some(item => item.value === next)) return;
    const available = strategiesForMarket(strategies(), next);
    const strategy = available.some(item => item.name === activeStrategy())
      ? activeStrategy() : defaultStrategy(available, next);
    configure({ market: next, strategy });
  };

  const selectStrategy = (name: string) => {
    if (strategiesForMarket(strategies(), market()).some(item => item.name === name)) configure({ strategy: name });
  };

  const refreshHistory = () => historyTick.set(historyTick() + 1);

  const saveCurrentView = async (name: string) => {
    await createScreeningView({
      name,
      strategy: activeStrategy(),
      market: market(),
      params: {
        max_results: maxResults(),
        risk_enabled: riskEnabled(),
        portfolio_diversity_enabled: portfolioEnabled(),
      },
    });
    savedViews.refetch();
    toast("视图已保存", { kind: "success", description: name });
  };

  const loadSavedView = (view: ScreeningSavedView) => {
    const nextMarket = MARKET_ITEMS.some(item => item.value === view.market) ? view.market : market();
    const available = strategiesForMarket(strategies(), nextMarket);
    const strategy = available.some(item => item.name === view.strategy) ? view.strategy : defaultStrategy(available, nextMarket);
    const params = view.params ?? {};
    configure({
      tab: "run", market: nextMarket, strategy,
      max_results: typeof params.max_results === "number" ? params.max_results : null,
      risk_enabled: typeof params.risk_enabled === "boolean" ? params.risk_enabled : true,
      portfolio_enabled: typeof params.portfolio_diversity_enabled === "boolean" ? params.portfolio_diversity_enabled : true,
    });
    toast(`已载入视图：${view.name}`, { kind: "success", description: "已恢复策略与参数，请重新运行选股" });
  };

  const removeSavedView = async (view: ScreeningSavedView) => {
    await deleteScreeningView(view.id);
    savedViews.refetch();
    toast("视图已删除", { kind: "success", description: view.name });
  };

  const refreshAll = () => {
    catalog.refetch();
    savedViews.refetch();
    refreshHistory();
    screeningStatus.refetch();
    hotspotTick.set(hotspotTick() + 1);
  };

  const currentDisplay = () => {
    const list = strategies();
    if (list.length === 0) return "内置选股";
    return strategyName(list, activeStrategy()) || "内置选股";
  };

  return (
    <Scroll class="flex-1 min-h-0" contentClass="gap-4 p-4 md:p-6">
      <View class="min-w-0 gap-1">
        <PageHeader
          title="智能选股"
          action={
            <Button
              variant="outline"
              onPress={refreshAll}
              loading={catalog.state() === "pending" || catalog.state() === "refreshing"}
              accessibilityLabel="刷新选股数据"
            >
              <Icon icon={RefreshCw} size={16} class="text-current" />
              <Text class="text-sm text-current">刷新</Text>
            </Button>
          }
        />
        <Text class="w-full text-sm text-muted-foreground">按策略包对行情+基本面快照做硬过滤、因子评分、风险与组合约束，并保存每次运行。</Text>
      </View>

      <If when={catalog.error()}>
        <If when={isServiceUnavailable(catalog.error())}>
          <DisabledAlert title="智能选股不可用" onRetry={() => catalog.refetch()} />
        </If>
        <If when={!isServiceUnavailable(catalog.error())}>
          <ErrorAlert title="无法加载选股策略" error={catalog.error()} onRetry={() => catalog.refetch()} />
        </If>
      </If>
      <If when={catalog.loading() && !catalog()}>
        <LoadingCard rows={5} label="正在加载选股策略" />
      </If>

      <If when={catalog() && !catalog.error()}>
        <View class="flex-row flex-wrap items-center gap-2">
          <Badge variant="secondary">内置策略 {strategies().length}</Badge>
          <Badge variant="secondary">A 股策略 {strategiesForMarket(strategies(), "cn").length}</Badge>
          <Badge variant="secondary">美股策略 {strategiesForMarket(strategies(), "us").length}</Badge>
          <Badge variant="secondary">历史运行 {history() ? runs().length : "—"}</Badge>
        </View>
        <SavedViewsPanel
          views={views()}
          loading={savedViews.loading() && !savedViews()}
          error={savedViews.error()}
          onRefresh={() => savedViews.refetch()}
          onSave={saveCurrentView}
          onLoad={loadSavedView}
          onDelete={removeSavedView}
          strategyLabel={(name) => strategyName(strategies(), name)}
        />

        <Tabs value={tab()} onChange={({ value }) => applyQuery({ ...applied(), tab: value })} class="min-h-0 min-w-0">
          <View class="flex-row flex-wrap items-center justify-between gap-2 border-b border-border">
            <TabsList variant="line" size="sm" accessibilityLabel="智能选股视图">
              <TabsTrigger value="strategies" selected={tab() === "strategies"}>策略库</TabsTrigger>
              <TabsTrigger value="check" selected={tab() === "check"}>硬过滤检查</TabsTrigger>
              <TabsTrigger value="run" selected={tab() === "run"}>运行选股</TabsTrigger>
              <TabsTrigger value="history" selected={tab() === "history"} accessibilityLabel="历史记录">
                <Text class="text-xs">历史记录</Text>
                <If when={history()}>
                  <Badge variant="secondary">{runs().length}</Badge>
                </If>
              </TabsTrigger>
            </TabsList>
            <View class="flex-row items-center gap-2 pb-1">
              <Text class="text-xs text-muted-foreground">当前策略</Text>
              <Badge variant="info">{currentDisplay()}</Badge>
              <If when={lastResult()}>
                <Badge variant="success" presentation="dot">{lastResult()!.picks.length} 个候选</Badge>
              </If>
            </View>
          </View>

          <TabsContent value="strategies" class="min-w-0 pt-3">
            <StrategyCatalog
              strategies={strategies()}
              selected={activeStrategy()}
              market={market()}
              onSelect={selectStrategy}
              onMarket={changeMarket}
              search={applied().search}
              onSearch={(search) => applyQuery({ ...applied(), search })}
            />
          </TabsContent>

          <TabsContent value="check" class="min-w-0 pt-3">
            <HardFilterTab
              strategies={strategies()}
              selected={activeStrategy()}
              market={market()}
              snapshotText={snapshotText()}
              onSnapshot={snapshotText.set}
              onUseSample={() => snapshotText.set(JSON.stringify(SAMPLE_SNAPSHOT, null, 2))}
              onMarket={changeMarket}
              onSelect={selectStrategy}
            />
          </TabsContent>

          <TabsContent value="run" class="min-w-0 pt-3">
            <RunTab
              strategies={strategies()}
              selected={activeStrategy()}
              market={market()}
              rowsText={rowsText()}
              maxResults={maxResults()}
              riskEnabled={riskEnabled()}
              portfolioEnabled={portfolioEnabled()}
              onRows={rowsText.set}
              onMaxResults={(max_results) => configure({ max_results })}
              onRisk={(risk_enabled) => configure({ risk_enabled })}
              onPortfolio={(portfolio_enabled) => configure({ portfolio_enabled })}
              onUseSample={() => rowsText.set(JSON.stringify(SAMPLE_ROWS, null, 2))}
              onMarket={changeMarket}
              onSelect={selectStrategy}
              runId={selectedRunId()}
              result={lastResult()}
              onResult={(result) => {
                applyQuery({ ...applied(), run_id: result?.run_id ?? "" });
                lastResult.set(result);
              }}
              onHistoryRefresh={refreshHistory}
            />
          </TabsContent>

          <TabsContent value="history" class="min-w-0 gap-4 pt-3">
            <Accordion value={statusOpen()} onChange={({ value }) => statusOpen.set(value)}>
              <AccordionItem value="engine">
                <AccordionTrigger>选股引擎状态与市场热点</AccordionTrigger>
                <AccordionPanel>
        <View class="gap-3 rounded-(--radius-md) border border-border bg-card p-3">
          <View class="flex-row justify-end">
            <Button
              variant="outline"
              size="xs"
              onPress={() => {
                screeningStatus.refetch();
                hotspotTick.set(hotspotTick() + 1);
              }}
              accessibilityLabel="刷新选股状态与热点"
            >
              <Text class="text-xs text-current">刷新状态/热点</Text>
            </Button>
          </View>
          <If when={screeningStatus.error()}>
            <If when={isServiceUnavailable(screeningStatus.error())}>
              <DisabledAlert title="选股状态不可用" onRetry={() => screeningStatus.refetch()} />
            </If>
            <If when={!isServiceUnavailable(screeningStatus.error())}>
              <ErrorAlert title="无法加载选股状态" error={screeningStatus.error()} onRetry={() => screeningStatus.refetch()} />
            </If>
          </If>
          <If when={screeningStatus.loading() && !screeningStatus()}>
            <LoadingCard rows={1} label="正在加载选股状态" />
          </If>
          <If when={screeningStatus()}>
            <View class="flex-row flex-wrap items-center gap-2">
              <Badge variant={screeningStatus()!.enabled ? "success" : "secondary"} presentation="dot">
                {screeningStatus()!.enabled ? "已启用" : "未启用"}
              </Badge>
              <Badge variant={screeningStatus()!.available ? "success" : "warning"} presentation="dot">
                {screeningStatus()!.available ? "可用" : "不可用"}
              </Badge>
              <Badge variant="secondary">引擎 {screeningStatus()!.engine === "builtin" ? "内置" : screeningStatus()!.engine || "—"}</Badge>
              <Badge variant="secondary">v{screeningStatus()!.version || screeningStatus()!.contract_version || "—"}</Badge>
              <Badge variant="secondary">策略 {screeningStatus()!.strategy_count ?? "—"}</Badge>
              <Badge variant="secondary">持久化运行 {screeningStatus()!.runs_persisted ?? "—"}</Badge>
              <If when={(screeningStatus()!.supported_markets?.length ?? 0) > 0}>
                <Badge variant="outline">市场 {screeningStatus()!.supported_markets!.map((m) => (m === "cn" ? "A股" : m === "us" ? "美股" : m.toUpperCase())).join(" / ")}</Badge>
              </If>
            </View>
          </If>
          <View class="flex-row flex-wrap items-end gap-2">
            <Field class="min-w-[140px] flex-1">
              <FieldLabel><Text>热点来源（可选）</Text></FieldLabel>
              <Input
                value={hotspotProviderInput()}
                onChange={({ value }) => onHotspotProviderInput(value)}
                onSubmit={commitHotspot}
                placeholder="例如 eastmoney"
                accessibilityLabel="热点来源"
              />
            </Field>
            <Field class="w-[120px]">
              <FieldLabel><Text>热点数量</Text></FieldLabel>
              <NumberInput
                value={hotspotTop()}
                onChange={({ value }) => applyQuery({ ...applied(), hotspot_top: value ?? 10 })}
                min={1}
                max={50}
                accessibilityLabel="热点数量"
              />
            </Field>
            <Button
              variant="outline"
              size="sm"
              loading={hotspots.loading()}
              onPress={() => hotspotTick.set(hotspotTick() + 1)}
              accessibilityLabel="加载市场热点"
            >
              <Text class="text-sm text-current">加载热点</Text>
            </Button>
          </View>
          <If when={hotspots.error()}>
            <If when={isServiceUnavailable(hotspots.error())}>
              <DisabledAlert title="市场热点不可用" onRetry={() => hotspots.refetch()} />
            </If>
            <If when={!isServiceUnavailable(hotspots.error())}>
              <ErrorAlert title="无法加载市场热点" error={hotspots.error()} onRetry={() => hotspots.refetch()} />
            </If>
          </If>
          <If when={hotspots.loading() && !hotspots()}>
            <LoadingCard rows={2} label="正在加载市场热点" />
          </If>
          <If when={hotspots()}>
            <View class="flex-row flex-wrap items-center gap-2">
              <Badge variant={hotspots()!.enabled === false ? "secondary" : "info"}>
                {hotspots()!.provider_used ? `来源 ${hotspots()!.provider_used}` : hotspots()!.provider || "热点"}
              </Badge>
              <Badge variant="secondary">共 {hotspots()!.hotspot_count ?? hotspots()!.hotspots?.length ?? 0} 条</Badge>
            </View>
            <If when={(hotspots()!.hotspots?.length ?? 0) === 0}>
              <Text class="text-xs text-muted-foreground">暂无热点数据。</Text>
            </If>
            <If when={(hotspots()!.hotspots?.length ?? 0) > 0}>
              <View class="gap-1.5">
                <Each of={hotspots()!.hotspots ?? []} key={(item, index) => `${index}-${hotspotSummary(item)}`}>
                  {(item, index) => (
                    <View class="flex-row flex-wrap items-center gap-2 rounded-(--radius-sm) border border-border bg-card px-2.5 py-1.5">
                      <Badge variant="secondary">#{index() + 1}</Badge>
                      <Text class="text-sm font-medium text-foreground">{hotspotName(item())}</Text>
                      <If when={hotspotScore(item()) !== null}>
                        <Badge variant="info">热度 {hotspotScore(item())!.toFixed(1)}</Badge>
                      </If>
                      <If when={hotspotNote(item())}>
                        <Text class="min-w-[120px] flex-1 truncate text-xs text-muted-foreground">{hotspotNote(item())}</Text>
                      </If>
                    </View>
                  )}
                </Each>
              </View>
            </If>
          </If>
        </View>

                </AccordionPanel>
              </AccordionItem>
            </Accordion>
            <HistoryTab
              runs={runs()}
              loading={history.loading()}
              error={history.error()}
              selectedRunId={selectedRunId()}
              onSelect={(runId) => applyQuery({ ...applied(), run_id: runId })}
              onRefresh={refreshHistory}
              strategies={strategies()}
            />
          </TabsContent>
        </Tabs>
      </If>
    </Scroll>
  );
}
