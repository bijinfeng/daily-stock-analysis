import { Scroll, Text, View, resource, signal, type JSX } from "nsh";
import { Icon } from "nsh-icon";
import { TextView } from "nsh/base";
import {
  Activity,
  Calendar,
  ChartLine,
  ChevronRight,
  CircleAlert,
  CircleCheck,
  FlaskConical,
  Plus,
  Sparkles,
  Star,
  TrendingDown,
  TrendingUp,
} from "nsh-icon-lucide";
import {
  Badge,
  Card,
  CardContent,
  CardDescription,
  CardHeader,
  CardTitle,
  Item,
  ItemActions,
  ItemContent,
  ItemDescription,
  ItemGroup,
  ItemMedia,
  ItemTitle,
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
} from "nsh-ui";
import { Button, Input, TabsTrigger } from "./components/ui";
import {
  analyzeStock,
  errorMessage,
  fetchAlertRules,
  fetchAnalysisHistory,
  fetchAnalysisReport,
  fetchAnalysisReportMarkdown,
  fetchAnalysisTaskFlow,
  fetchAnalysisTaskStatus,
  fetchAnalysisTasks,
  fetchQuote,
  fetchWatchlist,
  isServiceUnavailable,
  triggerMarketReview,
  type AnalysisReport,
  type AnalyzeResponse,
  type StockQuote,
} from "./api";
import { DisabledAlert, EmptyState, ErrorAlert, LoadingCard } from "./components";
import { fmtDateTime, fmtPct, fmtPrice } from "./format";
import { RightContextPanel } from "./chrome";
import { MarketFreshnessLine } from "./data-page";

function DirectionText(props: { change: number | null | undefined; size?: "sm" | "lg" }) {
  const value = () => props.change;
  const direction = () => ((value() ?? 0) > 0 ? "up" : (value() ?? 0) < 0 ? "down" : "flat");
  const color = () =>
    direction() === "up" ? "text-up" : direction() === "down" ? "text-down" : "text-muted-foreground";
  const icon = () => (direction() === "up" ? TrendingUp : TrendingDown);
  const cls = () => `${color()} ${props.size === "lg" ? "text-base" : "text-sm"} font-medium tabular-nums`;
  return (
    <View class="flex-row items-center justify-end gap-1">
      <Icon icon={icon()} size={props.size === "lg" ? 16 : 14} class={color()} />
      <Text class={cls()}>{fmtPct(value())}</Text>
    </View>
  );
}

function SectionHeader(props: { title: string; meta?: string; action?: JSX.Element }) {
  return (
    <View class="flex-row items-center justify-between gap-3">
      <View class="min-w-0 flex-row items-baseline gap-2">
        <Text class="text-sm font-semibold text-foreground" role="header" accessibilityLevel={2}>
          {props.title}
        </Text>
        <If when={props.meta}>
          <Text class="truncate text-xs text-muted-foreground">{props.meta}</Text>
        </If>
      </View>
      {props.action}
    </View>
  );
}

function quickResultLabel(result: AnalyzeResponse | null): string {
  const name = result?.meta?.stock_name?.trim() ?? "";
  const code = result?.meta?.stock_code?.trim() ?? "";
  const generic = !name || name === "股票" || name === "未知" || name === "未知股票";
  if (!generic) return name;
  return code || name || "已完成";
}

function QuickAnalysis(props: {
  query: string;
  analyzing: boolean;
  error: string;
  result: AnalyzeResponse | null;
  onQuery: (value: string) => void;
  onSubmit: () => void;
  onPick: (value: string) => void;
  onViewReport: () => void;
}) {
  return (
    <Card class="border-border bg-card shadow-none">
      <CardHeader class="gap-1">
        <CardTitle class="text-sm">快速分析</CardTitle>
        <CardDescription class="text-xs">输入代码创建分析，或输入问题后点击「策略问股」（不会自动发送）。</CardDescription>
      </CardHeader>
      <CardContent class="gap-3">
        <View class="flex-row items-end gap-2">
          <View class="min-w-0 flex-1 gap-1">
            <Text class="text-xs font-medium text-muted-foreground">股票代码或问题</Text>
            <Input
              value={props.query}
              onChange={({ value }) => props.onQuery(value)}
              onSubmit={() => props.onSubmit()}
              placeholder="例如 600519、AAPL，或输入问题"
              accessibilityLabel="股票代码或名称"
              cleanable={true}
              invalid={!!props.error}
            />
          </View>
          <Button onPress={props.onSubmit} loading={props.analyzing} disabled={props.analyzing} accessibilityLabel="创建分析">
            <Icon icon={Plus} size={16} />
            <Text class="text-sm text-current">创建分析</Text>
          </Button>
        </View>
        <If when={props.error}>
          <View class="flex-row items-start gap-1.5 rounded-(--radius-sm) bg-destructive-soft px-2 py-1.5">
            <Icon icon={CircleAlert} size={14} class="shrink-0 text-destructive" />
            <Text class="min-w-0 flex-1 text-xs text-destructive">{props.error}</Text>
          </View>
        </If>
        <If when={props.result}>
          <View class="flex-row items-start gap-1.5 rounded-(--radius-sm) bg-success-soft px-2 py-1.5">
            <Icon icon={CircleCheck} size={14} class="shrink-0 text-success" />
            <View class="min-w-0 flex-1 gap-0.5">
              <Text class="text-xs font-medium text-success">
                分析完成：{quickResultLabel(props.result)}
              </Text>
              <Text class="text-xs text-success">
                {props.result?.summary?.sentiment_score != null
                  ? `${props.result.summary.sentiment_score} 分 · `
                  : ""}
                {props.result?.summary?.operation_advice || props.result?.message || "已写入分析历史"}
              </Text>
              <Button variant="ghost" size="xs" class="self-start px-0" onPress={props.onViewReport} accessibilityLabel="查看分析报告">
                <Text class="text-xs text-success underline">查看报告</Text>
              </Button>
            </View>
          </View>
        </If>
      </CardContent>
    </Card>
  );
}

function SummaryOverview(props: {
  alertCount: number;
  watchCount: number;
  historyCount: number;
  loading: boolean;
  error: unknown;
  onOpenAlerts: () => void;
  onOpenData: () => void;
  onOpenHistory: () => void;
  onRetry: () => void;
}) {
  const unavailable = () => !!props.error || props.loading;
  const offlineNote = () => props.loading ? "正在加载首页概览。" : "离线或服务不可用，暂无法统计；恢复连接后重试。";
  return (
    <View class="gap-2">
      <SectionHeader
        title="需要处理"
        meta={props.loading ? "正在汇总" : props.error ? "离线，暂无法统计" : `${props.alertCount} 条启用提醒 · ${props.watchCount} 只自选`}
      />
      <If when={props.error}>
        <ErrorAlert title="无法加载首页概览" error={props.error} onRetry={props.onRetry} />
      </If>
      <ItemGroup class="overflow-hidden rounded-(--radius-md) border border-border bg-card">
        <Item size="sm" variant="default">
          <ItemMedia variant="icon">
            <Icon icon={CircleAlert} size={16} class="text-warning" />
          </ItemMedia>
          <ItemContent>
            <ItemTitle>启用中的提醒规则：{unavailable() ? "—" : `${props.alertCount} 条`}</ItemTitle>
            <ItemDescription>{unavailable() ? offlineNote() : props.alertCount > 0 ? `${props.alertCount} 条规则将在触发时通知你。` : "暂无启用中的提醒，可随时创建价格提醒。"}</ItemDescription>
          </ItemContent>
          <ItemActions>
            <Button variant="outline" size="xs" onPress={props.onOpenAlerts}>查看提醒</Button>
          </ItemActions>
        </Item>
        <View class="h-px bg-border" />
        <Item size="sm" variant="default">
          <ItemMedia variant="icon">
            <Icon icon={Star} size={16} class="text-info" />
          </ItemMedia>
          <ItemContent>
            <ItemTitle>自选股票：{unavailable() ? "—" : `${props.watchCount} 只`}</ItemTitle>
            <ItemDescription>{unavailable() ? offlineNote() : props.watchCount > 0 ? `正在关注 ${props.watchCount} 只股票，点击查看最新行情。` : "还没有自选股票，去数据中心添加关注。"}</ItemDescription>
          </ItemContent>
          <ItemActions>
            <Button variant="outline" size="xs" onPress={props.onOpenData}>查看行情</Button>
          </ItemActions>
        </Item>
        <View class="h-px bg-border" />
        <Item size="sm" variant="default">
          <ItemMedia variant="icon">
            <Icon icon={Calendar} size={16} class="text-muted-foreground" />
          </ItemMedia>
          <ItemContent>
            <ItemTitle>分析历史：{unavailable() ? "—" : `${props.historyCount} 条`}</ItemTitle>
            <ItemDescription>{unavailable() ? offlineNote() : props.historyCount > 0 ? `已保存 ${props.historyCount} 份分析报告，可随时回看。` : "完成一次快速分析后，报告会保存在这里。"}</ItemDescription>
          </ItemContent>
          <ItemActions>
            <Button variant="outline" size="xs" onPress={props.onOpenHistory}>查看详情</Button>
          </ItemActions>
        </Item>
      </ItemGroup>
    </View>
  );
}

function MarketOverview(props: {
  quote: StockQuote | null;
  loading: boolean;
  error: unknown;
  hasWatchlist: boolean;
  onRetry: () => void;
}) {
  return (
    <View class="gap-2">
      <SectionHeader title="市场概览" meta={props.quote ? `自选首只 · ${props.quote.stock_code}` : "自选首只行情"} />
      <If when={props.loading}>
        <LoadingCard rows={2} label="正在加载自选行情" />
      </If>
      <If when={props.error}>
        <ErrorAlert title="无法加载自选行情" error={props.error} onRetry={props.onRetry} />
      </If>
      <If when={!props.loading && !props.error && !props.hasWatchlist}>
        <EmptyState
          icon={ChartLine}
          title="暂无自选股票"
          description="添加自选股票后，首页会显示首只自选股的实时行情。"
        />
      </If>
      <If when={!props.loading && !props.error && props.hasWatchlist && !props.quote}>
        <EmptyState
          icon={ChartLine}
          title="暂无行情数据"
          description="自选首只股票暂时无法获取行情。"
          action={<Button variant="outline" size="sm" onPress={props.onRetry}>重试</Button>}
        />
      </If>
      <If when={!props.loading && !props.error && props.quote}>
        <View class="gap-2 overflow-hidden rounded-(--radius-md) border border-border bg-card p-3">
          <View class="flex-row items-center justify-between gap-3">
            <View class="min-w-0 gap-0.5">
              <Text class="truncate text-sm font-medium text-foreground">
                {props.quote?.stock_name || props.quote?.stock_code}
              </Text>
              <Text class="font-mono text-xs text-muted-foreground">{props.quote?.stock_code}</Text>
            </View>
            <View class="items-end gap-0.5">
              <Text class="font-mono text-lg font-semibold tabular-nums text-foreground">
                {fmtPrice(props.quote?.current_price)}
              </Text>
              <DirectionText change={props.quote?.change_percent} />
            </View>
          </View>
          <Text class="text-xs text-muted-foreground">
            行情时间 {props.quote?.update_time || "—"} · 今开 {fmtPrice(props.quote?.open)} · 最高 {fmtPrice(props.quote?.high)} · 最低 {fmtPrice(props.quote?.low)}
          </Text>
          <MarketFreshnessLine label="报价" freshness={props.quote?.freshness} />
        </View>
      </If>
    </View>
  );
}

const WATCH_COL = {
  name: "w-[132px] flex-none px-3",
  price: "w-[96px] flex-none items-end px-2",
  change: "w-[96px] flex-none items-end px-2",
  action: "w-[40px] flex-none items-end px-1",
};

function WatchlistTable(props: {
  codes: string[];
  quotes: Record<string, StockQuote | null>;
  quoteErrors: Record<string, unknown>;
  loading: boolean;
  error: unknown;
  onRetry: () => void;
  onPick: (code: string) => void;
  onOpenData: () => void;
}) {
  return (
    <View class="min-w-0 gap-2">
      <SectionHeader title="重点自选" meta={props.loading ? "正在加载" : props.error ? "离线，暂无法统计" : `共 ${props.codes.length} 只`} />
      <If when={props.loading}>
        <LoadingCard rows={2} label="正在加载自选列表" />
      </If>
      <If when={props.error}>
        <ErrorAlert title="无法加载自选列表" error={props.error} onRetry={props.onRetry} />
      </If>
      <If when={!props.loading && !props.error && props.codes.length === 0}>
        <EmptyState
          icon={Star}
          title="还没有自选股票"
          description="在数据中心添加自选股票后会显示在这里。"
          action={<Button variant="outline" size="sm" onPress={props.onOpenData}>去数据中心添加</Button>}
        />
      </If>
      <If when={!props.loading && !props.error && props.codes.length > 0}>
        <View class="overflow-hidden rounded-(--radius-md) border border-border bg-card">
          <Table size="sm" accessibilityLabel="重点自选股票">
            <TableHeader>
              <TableRow>
                <TableHead class={WATCH_COL.name}>股票代码</TableHead>
                <TableHead class={WATCH_COL.price}>最新价</TableHead>
                <TableHead class={WATCH_COL.change}>涨跌幅</TableHead>
                <TableHead class={WATCH_COL.action} />
              </TableRow>
            </TableHeader>
            <TableBody>
              <Each of={props.codes} key={(code) => code}>
                {(code) => (
                  <TableRow>
                    <TableCell class={WATCH_COL.name}>
                      <Text class="truncate font-mono text-sm text-foreground">{code()}</Text>
                    </TableCell>
                    <TableCell class={WATCH_COL.price}>
                      <Text class="font-mono text-sm tabular-nums text-foreground">
                        {props.quotes[code()]
                          ? fmtPrice(props.quotes[code()]!.current_price)
                          : props.loading
                            ? "—"
                            : props.quoteErrors[code()] ? "行情获取失败" : "暂无行情"}
                      </Text>
                    </TableCell>
                    <TableCell class={WATCH_COL.change}>
                      {props.quotes[code()] ? (
                        <DirectionText change={props.quotes[code()]!.change_percent} />
                      ) : props.loading ? (
                        <Text class="text-sm text-muted-foreground">—</Text>
                      ) : (
                        <Button variant="ghost" size="xs" onPress={props.onRetry} accessibilityLabel={`重试 ${code()} 行情`}>
                          <Text class="text-xs text-current">重试</Text>
                        </Button>
                      )}
                    </TableCell>
                    <TableCell class={WATCH_COL.action}>
                      <Button
                        variant="ghost"
                        iconOnly
                        size="xs"
                        accessibilityLabel={`分析 ${code()}`}
                        onPress={() => props.onPick(code())}
                      >
                        <Icon icon={ChevronRight} size={14} />
                      </Button>
                    </TableCell>
                  </TableRow>
                )}
              </Each>
            </TableBody>
          </Table>
          <Each of={props.codes.filter((code) => !!props.quotes[code])} key={(code) => code}>
            {(code) => (
              <View class="border-t border-border px-3 py-2">
                <MarketFreshnessLine label={code()} freshness={props.quotes[code()]?.freshness} />
              </View>
            )}
          </Each>
        </View>
      </If>
    </View>
  );
}

function RecentAnalyses(props: {
  items: {
    id: number | null;
    query_id: string;
    stock_code: string;
    stock_name?: string | null;
    sentiment_score?: number | null;
    operation_advice?: string | null;
    analysis_summary?: string | null;
    created_at?: string | null;
  }[];
  total: number;
  loading: boolean;
  error: unknown;
  title?: string;
  onRetry: () => void;
  onAnalyze: (code: string) => void;
}) {
  return (
    <View class="min-w-0 gap-2">
      <SectionHeader title={props.title ?? "最近分析"} meta={props.loading ? "正在加载" : props.error ? "离线，暂无法统计" : `共 ${props.total} 条`} />
      <If when={props.loading}>
        <LoadingCard rows={3} label="正在加载最近分析" />
      </If>
      <If when={props.error}>
        <ErrorAlert title="无法加载最近分析" error={props.error} onRetry={props.onRetry} />
      </If>
      <If when={!props.loading && !props.error && props.items.length === 0}>
        <EmptyState
          icon={FlaskConical}
          title="暂无分析记录"
          description="在快速分析中输入股票代码，生成第一份分析报告。"
        />
      </If>
      <If when={!props.loading && !props.error && props.items.length > 0}>
        <View class="rounded-(--radius-md) border border-border bg-card">
          <Each of={props.items} key={(item) => `${item.id ?? item.query_id}-${item.created_at ?? ""}`}>
            {(item) => (
              <View class="min-h-12 flex-row items-center gap-3 border-b border-border px-3 py-2 last:border-b-0">
                <View class="size-7 shrink-0 items-center justify-center rounded-(--radius-sm) bg-muted">
                  <Icon icon={FlaskConical} size={14} class="text-muted-foreground" />
                </View>
                <View class="min-w-0 flex-1 gap-0">
                  <Text class="truncate text-sm font-medium text-foreground">
                    {item().stock_name && item().stock_name !== item().stock_code ? item().stock_name : item().stock_code}
                    <If when={!!item().stock_name && item().stock_name !== item().stock_code}>
                      <Text class="font-mono text-xs font-normal text-muted-foreground"> {item().stock_code}</Text>
                    </If>
                  </Text>
                  <Text class="truncate text-xs text-muted-foreground">
                    {item().analysis_summary || item().operation_advice || "已完成"}
                  </Text>
                </View>
                <View class="items-end gap-0.5">
                  <Badge variant="success" presentation="dot">
                    {item().sentiment_score != null ? `${item().sentiment_score} 分` : "已完成"}
                  </Badge>
                  <Text class="text-xs text-muted-foreground">{fmtDateTime(item().created_at)}</Text>
                </View>
                <Button
                  variant="ghost"
                  iconOnly
                  size="xs"
                  accessibilityLabel={`查看 ${item().stock_code} 分析`}
                  onPress={() => props.onAnalyze(item().stock_code)}
                >
                  <Icon icon={ChevronRight} size={14} />
                </Button>
              </View>
            )}
          </Each>
        </View>
      </If>
    </View>
  );
}

function reportText(report: AnalysisReport | null | undefined, keys: string[]): string {
  for (const key of keys) {
    const value = report?.[key];
    if (typeof value === "string" && value.trim()) return value;
    if (typeof value === "number" || typeof value === "boolean") return String(value);
  }
  return "—";
}

const TASK_STATUS_LABEL: Record<string, string> = {
  pending: "排队中",
  queued: "排队中",
  running: "运行中",
  completed: "已完成",
  failed: "失败",
  cancelled: "已取消",
  succeeded: "已完成",
};

const TASK_TYPE_LABEL: Record<string, string> = {
  analysis: "个股分析",
  stock_analysis: "个股分析",
  market_review: "市场复盘",
  review: "市场复盘",
  screening: "选股扫描",
  backtest: "历史回测",
};

function taskStatusLabel(value: string | null | undefined): string {
  if (!value) return "未知";
  return TASK_STATUS_LABEL[value] ?? value;
}

function taskTypeLabel(value: string | null | undefined): string {
  if (!value) return "个股分析";
  return TASK_TYPE_LABEL[value] ?? value;
}

const STOCK_CODE_RE = /^[0-9A-Za-z.]{1,16}$/;

function validStockCode(value: string): boolean {
  return STOCK_CODE_RE.test(value);
}

function taskIdOf(task: { task_id?: string; id?: string }): string {
  return task.task_id || task.id || "";
}

export function HomePage(props: {
  query: string;
  refreshTick?: number;
  onQuery: (value: string) => void;
  onPick: (value: string) => void;
  onOpenAgent: (question?: string) => void;
  onRunScan: () => void;
  onOpenAlerts: () => void;
  onOpenData: () => void;
}) {
  const tab = signal("overview");
  const refreshTick = signal(0);
  const analyzing = signal(false);
  const analyzeError = signal("");
  const analyzeResult = signal<AnalyzeResponse | null>(null);
  const tasksTick = signal(0);
  const selectedTaskId = signal("");
  const selectedReportId = signal("");
  const reviewDate = signal("");
  const reviewBusy = signal(false);
  const reviewResult = signal<{ task_id?: string; status?: string; message?: string | null } | null>(null);
  const reviewError = signal("");
  const reportTick = signal(0);

  const sourceKey = () => `${refreshTick()}|${props.refreshTick ?? 0}`;
  const history = resource(sourceKey, async (_tick, { signal: abort }) =>
    fetchAnalysisHistory({ limit: 5 }, abort),
  );
  const watchlist = resource(sourceKey, async (_tick, { signal: abort }) => fetchWatchlist(abort));
  const alerts = resource(sourceKey, async (_tick, { signal: abort }) =>
    fetchAlertRules({ page_size: 100 }, abort),
  );
  const codes = () => watchlist()?.stock_codes ?? [];
  const firstCode = () => codes()[0] ?? "";
  const quotes = resource(
    () => `${sourceKey()}|${codes().join(",")}`,
    async (key, { signal: abort }) => {
      const list = key.split("|").slice(2).join("|").split(",").filter(Boolean);
      const entries = await Promise.all(
        list.map(async (code) => {
          try {
            return { code, quote: await fetchQuote(code, abort), error: null };
          } catch (error) {
            return { code, quote: null, error };
          }
        }),
      );
      return {
        values: Object.fromEntries(entries.map((entry) => [entry.code, entry.quote])) as Record<string, StockQuote | null>,
        errors: Object.fromEntries(entries.filter((entry) => entry.error).map((entry) => [entry.code, entry.error])) as Record<string, unknown>,
      };
    },
  );
  const tasks = resource(tasksTick, async (_tick, { signal: abort }) =>
    fetchAnalysisTasks({ limit: 20 }, abort),
  );
  const taskStatus = resource(
    () => selectedTaskId() || null,
    async (taskId, { signal: abort }) => (taskId ? fetchAnalysisTaskStatus(taskId, abort) : null),
  );
  const taskFlow = resource(
    () => selectedTaskId() || null,
    async (taskId, { signal: abort }) => (taskId ? fetchAnalysisTaskFlow(taskId, abort) : null),
  );
  const report = resource(
    () => (selectedReportId() ? `${selectedReportId()}|${reportTick()}` : null),
    async (key, { signal: abort }) => {
      if (!key) return null;
      const id = key.split("|")[0];
      return fetchAnalysisReport(id, abort);
    },
  );
  const reportMarkdown = resource(
    () => (selectedReportId() ? `${selectedReportId()}|${reportTick()}` : null),
    async (key, { signal: abort }) => {
      if (!key) return null;
      const id = key.split("|")[0];
      return fetchAnalysisReportMarkdown(id, abort);
    },
  );
  const taskItems = () => tasks()?.tasks ?? tasks()?.items ?? [];

  const startMarketReview = async () => {
    if (reviewBusy()) return;
    reviewBusy.set(true);
    reviewError.set("");
    reviewResult.set(null);
    try {
      const date = reviewDate().trim();
      const result = await triggerMarketReview({
        region: "cn",
        ...(date ? { trade_date: date } : {}),
      });
      reviewResult.set(result);
      toast("市场复盘任务已创建", {
        kind: "success",
        description: result.task_id || result.message || "已接受",
      });
      tasksTick.set(tasksTick() + 1);
    } catch (err) {
      const message = isServiceUnavailable(err) ? "分析服务暂时不可用" : errorMessage(err);
      reviewError.set(message);
      toast("创建市场复盘失败", { kind: "error", description: message });
    } finally {
      reviewBusy.set(false);
    }
  };

  const historyItems = () => history()?.items ?? [];
  const historyTotal = () => history()?.total ?? 0;
  const enabledAlerts = () => (alerts()?.items ?? []).filter((rule) => rule.enabled).length;
  const overviewLoading = () =>
    (history.loading() && !history()) ||
    (watchlist.loading() && !watchlist()) ||
    (alerts.loading() && !alerts());
  const overviewError = () => history.error() ?? watchlist.error() ?? alerts.error();
  const refresh = () => refreshTick.set(refreshTick() + 1);

  const submit = async () => {
    if (analyzing()) return;
    const value = props.query.trim();
    if (!value) {
      analyzeError.set("请输入股票代码");
      return;
    }
    if (!validStockCode(value)) {
      analyzeError.set("股票代码格式无效：仅支持字母、数字和 .，最多 16 位");
      return;
    }
    analyzeError.set("");
    analyzeResult.set(null);
    analyzing.set(true);
    try {
      const response = await analyzeStock(value);
      analyzeResult.set(response);
      refresh();
    } catch (err) {
      const message = isServiceUnavailable(err)
        ? "分析服务暂时不可用，请稍后重试或检查服务配置。"
        : errorMessage(err);
      analyzeError.set(message);
      toast("创建分析失败", { kind: "error", description: message });
    } finally {
      analyzing.set(false);
    }
  };

  return (
    <View class="min-w-0 flex-1">
      <Tabs value={tab()} class="flex-1 min-h-0" onChange={({ value }) => tab.set(value)}>
        <View class="flex-row items-center justify-between gap-3 border-b border-border bg-background px-4">
          <TabsList variant="line" size="sm" accessibilityLabel="工作台视图">
            <TabsTrigger value="overview" selected={tab() === "overview"}>概览</TabsTrigger>
            <TabsTrigger value="signals" selected={tab() === "signals"}>决策信号</TabsTrigger>
            <TabsTrigger value="tasks" selected={tab() === "tasks"}>分析任务</TabsTrigger>
          </TabsList>
          <View class="flex-row items-center gap-2">
            <Button variant="ghost" size="xs" onPress={() => props.onOpenAgent(props.query)}>
              <Icon icon={Sparkles} size={14} class="text-current" />
              <Text class="text-xs text-current">策略问股</Text>
            </Button>
          </View>
        </View>

        <TabsContent value="overview" class="flex-1 min-h-0">
          <View class="min-h-0 flex-1 flex-row">
            <View class="min-w-0 flex-1">
              <Scroll class="flex-1 min-h-0" contentClass="gap-4 p-4">
                <Text class="absolute h-px w-px overflow-hidden opacity-0" role="header" accessibilityLevel={1}>今日概览</Text>
                <SummaryOverview
                  alertCount={enabledAlerts()}
                  watchCount={codes().length}
                  historyCount={historyTotal()}
                  loading={overviewLoading()}
                  error={overviewError()}
                  onOpenAlerts={props.onOpenAlerts}
                  onOpenData={props.onOpenData}
                  onOpenHistory={() => tab.set("tasks")}
                  onRetry={() => { history.refetch(); watchlist.refetch(); alerts.refetch(); }}
                />

                <If when={!watchlist.loading() && !watchlist.error() && codes().length === 0 && !quotes.loading()}>
                  <EmptyState
                    icon={Star}
                    title="还没有自选股票"
                    description="添加自选股票后，首页会显示重点自选与实时行情。"
                    action={
                      <View class="flex-row flex-wrap items-center gap-2">
                        <Button variant="outline" size="sm" onPress={props.onOpenData}>查看行情</Button>
                        <Button variant="outline" size="sm" onPress={props.onOpenAlerts}>创建提醒</Button>
                      </View>
                    }
                  />
                </If>
                <View class="flex-row flex-wrap gap-4">
                  <View class="min-w-80 flex-[1.3] gap-4">
                    <If when={codes().length > 0 || watchlist.loading() || watchlist.error()}>
                      <MarketOverview
                        quote={quotes()?.values[firstCode()] ?? null}
                        loading={quotes.loading() || watchlist.loading()}
                        error={watchlist.error() ?? quotes.error() ?? quotes()?.errors[firstCode()]}
                        hasWatchlist={codes().length > 0}
                        onRetry={() => { refresh(); quotes.refetch(); }}
                      />
                    </If>
                    <QuickAnalysis
                      query={props.query}
                      analyzing={analyzing()}
                      error={analyzeError()}
                      result={analyzeResult()}
                      onQuery={props.onQuery}
                      onSubmit={submit}
                      onPick={props.onPick}
                      onViewReport={() => {
                        const code = analyzeResult()?.meta?.stock_code;
                        if (code) props.onPick(code);
                        else props.onOpenAgent();
                      }}
                    />
                  </View>
                  <If when={codes().length > 0 || watchlist.loading() || watchlist.error()}>
                    <View class="min-w-[392px] flex-1">
                      <WatchlistTable
                        codes={codes()}
                        quotes={quotes()?.values ?? {}}
                        quoteErrors={quotes()?.errors ?? {}}
                        loading={quotes.loading() || watchlist.loading()}
                        error={watchlist.error() ?? quotes.error()}
                        onRetry={() => { refresh(); quotes.refetch(); }}
                        onPick={props.onPick}
                        onOpenData={props.onOpenData}
                      />
                    </View>
                  </If>
                </View>

                <RecentAnalyses
                  items={historyItems()}
                  total={historyTotal()}
                  loading={history.loading() && !history()}
                  error={history.error()}
                  onRetry={() => history.refetch()}
                  onAnalyze={props.onPick}
                />
              </Scroll>
            </View>
            <RightContextPanel />
          </View>
        </TabsContent>

        <TabsContent value="signals" class="flex-1 min-h-0">
          <View class="min-h-0 flex-1 flex-row">
            <View class="min-w-0 flex-1">
              <Scroll class="flex-1 min-h-0" contentClass="gap-4 p-4">
                <Text class="text-xl font-semibold text-foreground" role="header" accessibilityLevel={1}>
                  自选关注
                </Text>
                <Text class="text-sm text-muted-foreground">
                  管理当前自选股票，点击即可快速发起分析；完整决策信号请在「决策信号」页面查看。
                </Text>
                <If when={watchlist.loading() && !watchlist()}>
                  <LoadingCard rows={2} label="正在加载自选列表" />
                </If>
                <If when={watchlist.error()}>
                  <ErrorAlert title="无法加载自选列表" error={watchlist.error()} onRetry={() => watchlist.refetch()} />
                </If>
                <If when={!watchlist.loading() && !watchlist.error() && codes().length === 0}>
                  <EmptyState
                    icon={Activity}
                    title="暂无自选股票"
                    description="在数据中心添加自选股票后，可在这里快速发起分析。"
                    action={<Button variant="outline" size="sm" onPress={props.onOpenData}>去数据中心添加</Button>}
                  />
                </If>
                <If when={codes().length > 0}>
                  <View class="gap-0 overflow-hidden rounded-(--radius-md) border border-border bg-card">
                    <Each of={codes()} key={(code) => code}>
                      {(code) => (
                        <View class="min-h-14 flex-row items-center gap-3 border-b border-border px-3 last:border-b-0">
                          <Text class="font-mono text-sm text-foreground">{code()}</Text>
                          <View class="flex-1" />
                          <Button variant="ghost" size="xs" onPress={() => props.onPick(code())}>分析</Button>
                        </View>
                      )}
                    </Each>
                  </View>
                </If>
              </Scroll>
            </View>
            <RightContextPanel />
          </View>
        </TabsContent>

        <TabsContent value="tasks" class="flex-1 min-h-0">
          <View class="min-h-0 flex-1 flex-row">
            <View class="min-w-0 flex-1">
              <Scroll class="flex-1 min-h-0" contentClass="gap-4 p-4">
                <View class="flex-row flex-wrap items-center justify-between gap-2">
                  <View class="gap-0.5">
                    <Text class="text-xl font-semibold text-foreground" role="header" accessibilityLevel={1}>
                      分析任务
                    </Text>
                    <Text class="text-sm text-muted-foreground">
                      跟踪分析任务进度、查看历史报告，并可触发市场复盘。
                    </Text>
                  </View>
                  <Button variant="outline" size="sm" onPress={() => tasksTick.set(tasksTick() + 1)} accessibilityLabel="刷新分析任务">
                    <Text class="text-sm text-current">刷新任务</Text>
                  </Button>
                </View>

                <View class="gap-2 rounded-(--radius-md) border border-border bg-card p-3">
                  <Text class="text-sm font-medium text-foreground">市场复盘</Text>
                  <View class="flex-row flex-wrap items-end gap-2">
                    <Input
                      value={reviewDate()}
                      onChange={({ value }) => reviewDate.set(value)}
                      placeholder="可选交易日期 YYYY-MM-DD"
                      accessibilityLabel="市场复盘日期"
                      class="min-w-[180px] flex-1"
                    />
                    <Button size="sm" loading={reviewBusy()} onPress={startMarketReview} accessibilityLabel="创建市场复盘">
                      <Text class="text-sm text-current">创建市场复盘</Text>
                    </Button>
                  </View>
                  <If when={reviewError()}>
                    <Text class="text-xs text-destructive">{reviewError()}</Text>
                  </If>
                  <If when={reviewResult()}>
                    <Text class="text-xs text-muted-foreground">
                      已提交任务 {reviewResult()!.task_id || "—"} · {reviewResult()!.status || "pending"}
                    </Text>
                  </If>
                </View>

                <View class="gap-2">
                  <SectionHeader title="任务列表" meta={`共 ${taskItems().length} 条`} />
                  <If when={tasks.error()}>
                    <If when={isServiceUnavailable(tasks.error())}>
                      <DisabledAlert title="分析任务不可用" onRetry={() => tasks.refetch()} />
                    </If>
                    <If when={!isServiceUnavailable(tasks.error())}>
                      <ErrorAlert title="无法加载分析任务" error={tasks.error()} onRetry={() => tasks.refetch()} />
                    </If>
                  </If>
                  <If when={tasks.loading() && !tasks()}>
                    <LoadingCard rows={2} label="正在加载分析任务" />
                  </If>
                  <If when={tasks() && !tasks.error() && taskItems().length === 0}>
                    <EmptyState icon={FlaskConical} title="暂无分析任务" description="创建分析或市场复盘后，任务会显示在这里。" />
                  </If>
                  <If when={taskItems().length > 0}>
                    <View class="rounded-(--radius-md) border border-border bg-card">
                      <Each of={taskItems()} key={(task) => taskIdOf(task) || `${task.created_at ?? ""}-${task.status ?? ""}`}>
                        {(task) => (
                          <View class="flex-row flex-wrap items-center gap-2 border-b border-border px-3 py-2 last:border-b-0">
                            <Badge variant={task().status === "completed" ? "success" : task().status === "failed" ? "destructive" : "info"}>
                              {taskStatusLabel(task().status)}
                            </Badge>
                            <Text class="w-[128px] truncate text-xs text-foreground">{taskTypeLabel(task().task_type || task().kind)}</Text>
                            <Text class="min-w-[140px] flex-1 truncate font-mono text-xs text-muted-foreground">
                              {taskIdOf(task()) || "—"}
                            </Text>
                            <Text class="text-xs text-muted-foreground">{fmtDateTime(task().created_at)}</Text>
                            <Button
                              variant="ghost"
                              size="xs"
                              disabled={!taskIdOf(task())}
                              onPress={() => selectedTaskId.set(taskIdOf(task()))}
                              accessibilityLabel={`查看任务 ${taskIdOf(task())}`}
                            >
                              <Text class="text-xs text-current">详情</Text>
                            </Button>
                          </View>
                        )}
                      </Each>
                    </View>
                  </If>
                  <If when={selectedTaskId()}>
                    <View class="gap-2 rounded-(--radius-md) border border-border bg-card p-3">
                      <View class="flex-row flex-wrap items-center justify-between gap-2">
                        <Text class="text-sm font-medium text-foreground">任务详情 {selectedTaskId()}</Text>
                        <Button variant="ghost" size="xs" onPress={() => { taskStatus.refetch(); taskFlow.refetch(); }} accessibilityLabel="刷新任务详情">
                          <Text class="text-xs text-current">刷新详情</Text>
                        </Button>
                      </View>
                      <If when={taskStatus.error()}>
                        <ErrorAlert title="无法加载任务状态" error={taskStatus.error()} onRetry={() => taskStatus.refetch()} />
                      </If>
                      <If when={taskStatus.loading() && !taskStatus()}>
                        <LoadingCard rows={2} label="正在加载任务状态" />
                      </If>
                      <If when={taskStatus()}>
                        <Text class="text-xs text-foreground">
                          状态：{taskStatusLabel(taskStatus()!.status)} · 进度：{taskStatus()!.progress ?? 0}%
                          {taskStatus()!.message ? ` · ${taskStatus()!.message}` : ""}
                        </Text>
                        <If when={taskStatus()!.error}>
                          <Text class="text-xs text-destructive">错误：{taskStatus()!.error}</Text>
                        </If>
                        <If when={taskStatus()!.record_id}>
                          <Button variant="outline" size="xs" class="self-start" onPress={() => selectedReportId.set(String(taskStatus()!.record_id))} accessibilityLabel="查看任务报告">
                            <Text class="text-xs text-current">查看任务报告</Text>
                          </Button>
                        </If>
                      </If>
                      <If when={taskFlow.error()}>
                        <ErrorAlert title="无法加载任务流程" error={taskFlow.error()} onRetry={() => taskFlow.refetch()} />
                      </If>
                      <If when={taskFlow()}>
                        <Each of={taskFlow()!.steps ?? taskFlow()!.flow ?? []} key={(step, index) => `${index}-${step.step ?? ""}`}>
                          {(step) => (
                            <Text class="text-xs text-muted-foreground">· {step().step || "步骤"}：{taskStatusLabel(step().status)}</Text>
                          )}
                        </Each>
                      </If>
                    </View>
                  </If>
                </View>

                <View class="gap-2">
                  <RecentAnalyses
                    title="历史报告"
                    items={historyItems()}
                    total={historyTotal()}
                    loading={history.loading() && !history()}
                    error={history.error()}
                    onRetry={() => history.refetch()}
                    onAnalyze={props.onPick}
                  />
                  <If when={historyItems().length > 0}>
                    <View class="gap-2 rounded-(--radius-md) border border-border bg-card p-3">
                      <View class="gap-0.5">
                        <Text class="text-sm font-medium text-foreground">选择报告查看正文</Text>
                        <Text class="text-xs text-muted-foreground">点击下方报告，查看结构化摘要与 Markdown 原文。</Text>
                      </View>
                      <View class="flex-row flex-wrap gap-2">
                        <Each of={historyItems()} key={(item) => `${item.id ?? item.query_id}`}>
                          {(item) => {
                            const label = item().stock_name && item().stock_name !== item().stock_code ? item().stock_name : item().stock_code;
                            return (
                              <Button
                                variant="outline"
                                size="xs"
                                disabled={item().id === null}
                                onPress={() => selectedReportId.set(String(item().id ?? item().query_id))}
                                accessibilityLabel={`查看报告 ${item().id ?? item().query_id}`}
                              >
                                <Text class="max-w-[160px] truncate text-xs text-current">
                                  {label} · {fmtDateTime(item().created_at)}
                                </Text>
                              </Button>
                            );
                          }}
                        </Each>
                      </View>
                      <If when={selectedReportId()}>
                        <View class="gap-2 border-t border-border pt-2">
                          <View class="flex-row flex-wrap items-center justify-between gap-2">
                            <Text class="text-sm font-medium text-foreground">报告 {selectedReportId()}</Text>
                            <Button variant="ghost" size="xs" onPress={() => reportTick.set(reportTick() + 1)} accessibilityLabel="刷新报告详情">
                              <Text class="text-xs text-current">刷新报告</Text>
                            </Button>
                          </View>
                          <If when={report.error()}>
                            <ErrorAlert title="无法加载报告详情" error={report.error()} onRetry={() => report.refetch()} />
                          </If>
                          <If when={report.loading() && !report()}>
                            <LoadingCard rows={2} label="正在加载报告详情" />
                          </If>
                          <If when={report()}>
                            <Text class="text-sm text-foreground">
                              {reportText(report(), ["stock_name", "stock_code"])} · 建议 {reportText(report(), ["operation_advice", "action_label", "action"])} · 评分 {reportText(report(), ["sentiment_score"])}
                            </Text>
                            <Text class="text-xs text-muted-foreground">
                              摘要：{reportText(report(), ["analysis_summary", "summary", "trend_prediction"])}
                            </Text>
                          </If>
                          <If when={reportMarkdown.error()}>
                            <ErrorAlert title="无法加载 Markdown 报告" error={reportMarkdown.error()} onRetry={() => reportMarkdown.refetch()} />
                          </If>
                          <If when={reportMarkdown.loading() && !reportMarkdown()}>
                            <LoadingCard rows={2} label="正在加载 Markdown" />
                          </If>
                          <If when={reportMarkdown()}>
                            <Text class="text-xs font-medium text-muted-foreground">Markdown</Text>
                            <TextView
                              markdown={reportMarkdown()!.content}
                              selectable
                              class="min-w-0 rounded-(--radius-sm) bg-muted p-3 text-foreground"
                            />
                          </If>
                        </View>
                      </If>
                    </View>
                  </If>
                </View>
              </Scroll>
            </View>
            <RightContextPanel />
          </View>
        </TabsContent>
      </Tabs>
    </View>
  );
}
