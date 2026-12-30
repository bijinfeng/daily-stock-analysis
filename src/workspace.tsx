import { Scroll, Text, View, resource, signal, type JSX } from "nsh";
import { Icon } from "nsh-icon";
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
  Button,
  Card,
  CardContent,
  CardDescription,
  CardHeader,
  CardTitle,
  Input,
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
  TabsTrigger,
  toast,
} from "nsh-ui";
import {
  analyzeStock,
  errorMessage,
  fetchAlertRules,
  fetchAnalysisHistory,
  fetchQuote,
  fetchWatchlist,
  isServiceUnavailable,
  type AnalyzeResponse,
  type StockQuote,
} from "./api";
import { EmptyState, ErrorAlert, LoadingCard } from "./components";
import { fmtDateTime, fmtPct, fmtPrice } from "./format";
import { RightContextPanel } from "./chrome";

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

function QuickAnalysis(props: {
  query: string;
  analyzing: boolean;
  error: string;
  result: AnalyzeResponse | null;
  onQuery: (value: string) => void;
  onSubmit: () => void;
  onPick: (value: string) => void;
}) {
  return (
    <Card class="border-border bg-card shadow-none">
      <CardHeader class="gap-1">
        <CardTitle class="text-sm">快速分析</CardTitle>
        <CardDescription class="text-xs">输入股票代码，调用后端创建一条新的分析任务。</CardDescription>
      </CardHeader>
      <CardContent class="gap-3">
        <View class="flex-row items-end gap-2">
          <View class="min-w-0 flex-1 gap-1">
            <Text class="text-xs font-medium text-muted-foreground">股票代码</Text>
            <Input
              value={props.query}
              onChange={({ value }) => props.onQuery(value)}
              onSubmit={() => props.onSubmit()}
              placeholder="例如 600519、AAPL"
              accessibilityLabel="股票代码或名称"
              cleanable={true}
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
                分析完成：{props.result?.meta?.stock_name || props.result?.meta?.stock_code || "已完成"}
              </Text>
              <Text class="text-xs text-success">
                {props.result?.summary?.sentiment_score != null
                  ? `${props.result.summary.sentiment_score} 分 · `
                  : ""}
                {props.result?.summary?.operation_advice || props.result?.message || "已写入分析历史"}
              </Text>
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
}) {
  return (
    <View class="gap-2">
      <SectionHeader
        title="需要处理"
        meta={props.loading ? "正在汇总" : `${props.alertCount} 条启用提醒 · ${props.watchCount} 只自选`}
      />
      <If when={props.error}>
        <ErrorAlert title="无法加载首页概览" error={props.error} onRetry={() => {}} />
      </If>
      <ItemGroup class="overflow-hidden rounded-(--radius-md) border border-border bg-card">
        <Item size="sm" variant="default">
          <ItemMedia variant="icon">
            <Icon icon={CircleAlert} size={16} class="text-warning" />
          </ItemMedia>
          <ItemContent>
            <ItemTitle>启用中的提醒规则：{props.alertCount} 条</ItemTitle>
            <ItemDescription>来自 /api/v1/alerts/rules 的实时启用数量。</ItemDescription>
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
            <ItemTitle>自选股票：{props.watchCount} 只</ItemTitle>
            <ItemDescription>来自 /api/v1/stocks/watchlist 的当前列表。</ItemDescription>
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
            <ItemTitle>分析历史：{props.historyCount} 条</ItemTitle>
            <ItemDescription>最近分析记录保存在后端分析历史中。</ItemDescription>
          </ItemContent>
          <ItemActions>
            <Button variant="ghost" size="xs" onPress={props.onOpenHistory}>查看</Button>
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
        <EmptyState icon={ChartLine} title="暂无行情数据" description="自选首只股票暂时无法获取行情。" />
      </If>
      <If when={props.quote}>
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
            更新于 {props.quote?.update_time || "—"} · 今开 {fmtPrice(props.quote?.open)} · 最高 {fmtPrice(props.quote?.high)} · 最低 {fmtPrice(props.quote?.low)}
          </Text>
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
  quote: StockQuote | null;
  loading: boolean;
  error: unknown;
  onRetry: () => void;
  onPick: (code: string) => void;
}) {
  return (
    <View class="gap-2">
      <SectionHeader title="重点自选" meta={`共 ${props.codes.length} 只`} />
      <If when={props.loading}>
        <LoadingCard rows={2} label="正在加载自选列表" />
      </If>
      <If when={props.error}>
        <ErrorAlert title="无法加载自选列表" error={props.error} onRetry={props.onRetry} />
      </If>
      <If when={!props.loading && !props.error && props.codes.length === 0}>
        <EmptyState icon={Star} title="还没有自选股票" description="通过后端自选接口添加股票后会显示在这里。" />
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
                        {props.quote && props.quote.stock_code === code()
                          ? fmtPrice(props.quote.current_price)
                          : "—"}
                      </Text>
                    </TableCell>
                    <TableCell class={WATCH_COL.change}>
                      {props.quote && props.quote.stock_code === code() ? (
                        <DirectionText change={props.quote.change_percent} />
                      ) : (
                        <Text class="text-sm text-muted-foreground">—</Text>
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
  onRetry: () => void;
  onAnalyze: (code: string) => void;
}) {
  return (
    <View class="gap-2">
      <SectionHeader title="最近分析" meta={`共 ${props.total} 条`} />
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
          description="在快速分析中输入股票代码创建第一条分析。"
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
                    {item().stock_name || item().stock_code}{" "}
                    <Text class="font-mono text-xs font-normal text-muted-foreground">{item().stock_code}</Text>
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

export function HomePage(props: {
  query: string;
  refreshTick?: number;
  onQuery: (value: string) => void;
  onPick: (value: string) => void;
  onOpenAgent: () => void;
  onRunScan: () => void;
  onOpenAlerts: () => void;
  onOpenData: () => void;
}) {
  const tab = signal("overview");
  const refreshTick = signal(0);
  const analyzing = signal(false);
  const analyzeError = signal("");
  const analyzeResult = signal<AnalyzeResponse | null>(null);

  const sourceKey = () => `${refreshTick()}|${props.refreshTick ?? 0}`;
  const history = resource(sourceKey, async (_tick, { signal: abort }) =>
    fetchAnalysisHistory({ limit: 5 }, abort),
  );
  const watchlist = resource(sourceKey, async (_tick, { signal: abort }) => fetchWatchlist(abort));
  const alerts = resource(sourceKey, async (_tick, { signal: abort }) =>
    fetchAlertRules({ page_size: 100 }, abort),
  );
  const firstCode = () => watchlist()?.stock_codes?.[0] ?? "";
  const quote = resource(
    () => (firstCode() ? firstCode() : null),
    async (code, { signal: abort }) => (code ? fetchQuote(code, abort) : null),
  );

  const codes = () => watchlist()?.stock_codes ?? [];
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
    analyzeError.set("");
    analyzeResult.set(null);
    analyzing.set(true);
    try {
      const response = await analyzeStock(value);
      analyzeResult.set(response);
      const label = response.meta?.stock_name || response.meta?.stock_code || value;
      toast(`分析完成：${label}`, {
        kind: "success",
        description:
          response.summary?.operation_advice || response.message || "已写入分析历史",
      });
      refresh();
    } catch (err) {
      const message = isServiceUnavailable(err)
        ? "分析服务暂时不可用，请确认 analysis-core 插件已启用。"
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
            <TabsTrigger value="overview">概览</TabsTrigger>
            <TabsTrigger value="signals">决策信号</TabsTrigger>
            <TabsTrigger value="tasks">分析任务</TabsTrigger>
          </TabsList>
          <View class="flex-row items-center gap-2">
            <Button variant="ghost" size="xs" onPress={props.onOpenAgent}>
              <Icon icon={Sparkles} size={14} class="text-current" />
              <Text class="text-xs text-current">策略助手</Text>
            </Button>
          </View>
        </View>

        <TabsContent value="overview" class="flex-1 min-h-0">
          <View class="min-h-0 flex-1 flex-row">
            <View class="min-w-0 flex-1">
              <Scroll class="flex-1 min-h-0" contentClass="gap-4 p-4">
                <SummaryOverview
                  alertCount={enabledAlerts()}
                  watchCount={codes().length}
                  historyCount={historyTotal()}
                  loading={overviewLoading()}
                  error={overviewError()}
                  onOpenAlerts={props.onOpenAlerts}
                  onOpenData={props.onOpenData}
                  onOpenHistory={() => tab.set("tasks")}
                />

                <View class="flex-row flex-wrap gap-4">
                  <View class="min-w-80 flex-[1.3] gap-4">
                    <MarketOverview
                      quote={quote() ?? null}
                      loading={(quote.loading() && !quote()) || (watchlist.loading() && !watchlist())}
                      error={quote.error()}
                      hasWatchlist={codes().length > 0}
                      onRetry={() => { refresh(); quote.refetch(); }}
                    />
                    <QuickAnalysis
                      query={props.query}
                      analyzing={analyzing()}
                      error={analyzeError()}
                      result={analyzeResult()}
                      onQuery={props.onQuery}
                      onSubmit={submit}
                      onPick={props.onPick}
                    />
                  </View>
                  <View class="min-w-[392px] flex-1">
                    <WatchlistTable
                      codes={codes()}
                      quote={quote() ?? null}
                      loading={watchlist.loading() && !watchlist()}
                      error={watchlist.error()}
                      onRetry={() => watchlist.refetch()}
                      onPick={props.onPick}
                    />
                  </View>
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
                  今日决策信号
                </Text>
                <Text class="text-sm text-muted-foreground">
                  当前自选列表来自后端接口；完整决策信号请在「决策信号」页面查看。
                </Text>
                <If when={watchlist.loading() && !watchlist()}>
                  <LoadingCard rows={2} label="正在加载自选列表" />
                </If>
                <If when={watchlist.error()}>
                  <ErrorAlert title="无法加载自选列表" error={watchlist.error()} onRetry={() => watchlist.refetch()} />
                </If>
                <If when={!watchlist.loading() && !watchlist.error() && codes().length === 0}>
                  <EmptyState icon={Activity} title="暂无自选股票" description="添加自选后可在这里快速发起分析。" />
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
                <Text class="text-xl font-semibold text-foreground" role="header" accessibilityLevel={1}>
                  分析任务
                </Text>
                <Text class="text-sm text-muted-foreground">
                  最近分析记录来自后端分析历史；运行选股和回测可前往对应模块。
                </Text>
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
      </Tabs>
    </View>
  );
}
