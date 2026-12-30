import { Scroll, Text, View, resource, signal } from "nsh";
import { Icon } from "nsh-icon";
import {
  Database,
  RefreshCw,
  Search,
  Activity,
} from "nsh-icon-lucide";
import {
  Badge,
  Field,
  FieldError,
  FieldLabel,
  Input,
  Select,
  Tabs,
  TabsContent,
  TabsList,
  TabsTrigger,
  Table,
  toast,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "nsh-ui";
import { Button } from "./components/ui";
import {
  type IntelligenceItem,
  type IntelligenceSearchResult,
  type IntelligenceSource,
  type MarketSnapshot,
  type SentimentSnapshot,
  type StockHistory,
  type StockQuote,
  createIntelligenceSource,
  createMarketSentimentNarrative,
  errorMessage,
  fetchDataCapabilities,
  fetchDataOverview,
  fetchIntelligenceItems,
  fetchIntelligenceSource,
  fetchIntelligenceSources,
  fetchMarketSentimentSnapshots,
  fetchMarketSentimentTrend,
  fetchMarketSnapshot,
  isServiceUnavailable,
  searchIntelligence,
  testIntelligenceSource,
  type DataOverview,
} from "./api";
import { DisabledAlert, EmptyState as SharedEmptyState, ErrorAlert, LoadingCard, PageHeader, SignedNumber } from "./components";
import { Accordion, AccordionItem, AccordionPanel, AccordionTrigger } from "nsh-ui";
import { directionOf, fmtAmount, fmtPrice, fmtVolume } from "./format";

const DAY_OPTIONS = [
  { value: "7", title: "近 7 日" },
  { value: "30", title: "近 30 日" },
  { value: "90", title: "近 90 日" },
  { value: "365", title: "近 365 日" },
];

const TABLE_COL = {
  date: "w-[108px] flex-none px-3",
  numeric: "w-[92px] flex-none items-end px-2",
  change: "w-[96px] flex-none items-end px-2",
  volume: "w-[112px] flex-none items-end px-2",
};

const ADJUSTMENT_LABELS: Record<string, string> = {
  qfq: "前复权",
  hfq: "后复权",
  none: "不复权",
  unknown: "未指定",
};

function adjustmentLabel(value: string): string {
  const key = (value || "").trim().toLowerCase();
  return ADJUSTMENT_LABELS[key] ?? (key ? "未指定" : "未指定");
}

function quoteName(quote: StockQuote, code: string): string {
  return quote.stock_name.trim() || code;
}

function QuoteSummary(props: { quote: StockQuote; history: StockHistory; days: number }) {
  const quote = () => props.quote;
  const name = () => quoteName(props.quote, quote().stock_code);
  const direction = () => directionOf(quote().change_percent);
  return (
    <View class="gap-3">
      <View class="flex-row flex-wrap items-start justify-between gap-4 rounded-(--radius-md) border border-border bg-card px-4 py-3">
        <View class="min-w-0 gap-1">
          <View class="flex-row flex-wrap items-center gap-2">
            <Text class="truncate text-lg font-semibold text-foreground" role="header" accessibilityLevel={2}>
              {name()}
            </Text>
            <Text class="font-mono text-xs text-muted-foreground">{quote().stock_code}</Text>
            <Badge variant="info">日线 · {adjustmentLabel(props.history.price_adjustment)}</Badge>
            <Badge variant="secondary">近 {props.days} 个交易日</Badge>
          </View>
          <View class="flex-row flex-wrap items-end gap-2">
            <Text class="font-mono text-3xl font-semibold tabular-nums text-foreground">
              {fmtPrice(quote().current_price)}
            </Text>
            <SignedNumber value={quote().change} size="lg" />
            <SignedNumber value={quote().change_percent} percent={true} size="lg" />
          </View>
          <Text class="text-xs text-muted-foreground">
            更新于 {quote().update_time || "—"}
            {direction() === "up" ? " · 上涨" : direction() === "down" ? " · 下跌" : " · 平盘"}
          </Text>
        </View>

        <View class="min-w-[248px] flex-row flex-wrap gap-x-5 gap-y-2">
          <View class="min-w-[104px] gap-0.5">
            <Text class="text-xs text-muted-foreground">今开 / 昨收</Text>
            <Text class="font-mono text-sm tabular-nums text-foreground">
              {fmtPrice(quote().open)} / {fmtPrice(quote().prev_close)}
            </Text>
          </View>
          <View class="min-w-[104px] gap-0.5">
            <Text class="text-xs text-muted-foreground">最高 / 最低</Text>
            <Text class="font-mono text-sm tabular-nums text-foreground">
              {fmtPrice(quote().high)} / {fmtPrice(quote().low)}
            </Text>
          </View>
          <View class="min-w-[104px] gap-0.5">
            <Text class="text-xs text-muted-foreground">成交量</Text>
            <Text class="font-mono text-sm tabular-nums text-foreground">
              {fmtVolume(quote().volume)} 手
            </Text>
          </View>
          <View class="min-w-[104px] gap-0.5">
            <Text class="text-xs text-muted-foreground">成交额</Text>
            <Text class="font-mono text-sm tabular-nums text-foreground">
              {fmtAmount(quote().amount)}
            </Text>
          </View>
        </View>
      </View>

      <View class="flex-row flex-wrap items-center gap-2">
        <Badge variant="secondary">代码 · {props.history.stock_code || quote().stock_code || "—"}</Badge>
        <Badge variant={direction() === "up" ? "destructive" : "success"}>
          {direction() === "up" ? "红涨" : direction() === "down" ? "绿跌" : "平盘"}
        </Badge>
        <Text class="text-xs text-muted-foreground">
          红涨绿跌，涨跌幅以昨收为基准；历史数据来自 SQLite 缓存或已配置数据源。
        </Text>
      </View>
    </View>
  );
}

function BarsTable(props: { history: StockHistory }) {
  const rows = () => props.history.data;
  return (
    <View class="gap-2">
      <View class="flex-row flex-wrap items-baseline justify-between gap-2">
        <View class="flex-row items-baseline gap-2">
          <Text class="text-sm font-semibold text-foreground" role="header" accessibilityLevel={2}>
            历史日线
          </Text>
          <Text class="text-xs text-muted-foreground">{rows().length} 条记录</Text>
        </View>
        <Text class="text-xs text-muted-foreground">价格口径：{adjustmentLabel(props.history.price_adjustment)}</Text>
      </View>
      <View class="overflow-hidden rounded-(--radius-md) border border-border bg-card">
        <Table size="sm" accessibilityLabel="历史日线行情">
          <TableHeader sticky={true}>
            <TableRow>
              <TableHead class={TABLE_COL.date}>日期</TableHead>
              <TableHead class={TABLE_COL.numeric}>开盘</TableHead>
              <TableHead class={TABLE_COL.numeric}>最高</TableHead>
              <TableHead class={TABLE_COL.numeric}>最低</TableHead>
              <TableHead class={TABLE_COL.numeric}>收盘</TableHead>
              <TableHead class={TABLE_COL.change}>涨跌幅</TableHead>
              <TableHead class={TABLE_COL.volume}>成交量</TableHead>
              <TableHead class={TABLE_COL.volume}>成交额</TableHead>
            </TableRow>
          </TableHeader>
          <TableBody>
            <Each of={rows()} key={(bar) => bar.date}>
              {(bar) => (
                <TableRow>
                  <TableCell class={TABLE_COL.date}>
                    <Text class="font-mono text-xs tabular-nums text-foreground">{bar().date}</Text>
                  </TableCell>
                  <TableCell class={TABLE_COL.numeric}>
                    <Text class="font-mono text-xs tabular-nums text-foreground">{fmtPrice(bar().open)}</Text>
                  </TableCell>
                  <TableCell class={TABLE_COL.numeric}>
                    <Text class="font-mono text-xs tabular-nums text-foreground">{fmtPrice(bar().high)}</Text>
                  </TableCell>
                  <TableCell class={TABLE_COL.numeric}>
                    <Text class="font-mono text-xs tabular-nums text-foreground">{fmtPrice(bar().low)}</Text>
                  </TableCell>
                  <TableCell class={TABLE_COL.numeric}>
                    <Text class="font-mono text-xs font-medium tabular-nums text-foreground">{fmtPrice(bar().close)}</Text>
                  </TableCell>
                  <TableCell class={TABLE_COL.change}>
                    <If when={bar().change_percent !== null}>
                      <SignedNumber value={bar().change_percent ?? 0} percent={true} />
                    </If>
                    <If when={bar().change_percent === null}>
                      <Text class="font-mono text-xs text-muted-foreground">—</Text>
                    </If>
                  </TableCell>
                  <TableCell class={TABLE_COL.volume}>
                    <Text class="font-mono text-xs tabular-nums text-foreground">{fmtVolume(bar().volume)}</Text>
                  </TableCell>
                  <TableCell class={TABLE_COL.volume}>
                    <Text class="font-mono text-xs tabular-nums text-foreground">{fmtAmount(bar().amount)}</Text>
                  </TableCell>
                </TableRow>
              )}
            </Each>
          </TableBody>
        </Table>
      </View>
    </View>
  );
}

function HistoryEmpty(props: { onRetry: () => void }) {
  return (
    <SharedEmptyState
      icon={Database}
      title="该股票暂无历史日线"
      description="数据源返回了空数据。请切换数据源或稍后重试。"
      action={
        <Button variant="outline" size="sm" onPress={props.onRetry}>重试</Button>
      }
    />
  );
}

function SnapshotBody(props: { snapshot: MarketSnapshot; days: number }) {
  if (props.snapshot.history.data.length === 0) {
    return null;
  }
  return (
    <View class="gap-4">
      <QuoteSummary quote={props.snapshot.quote} history={props.snapshot.history} days={props.days} />
      <BarsTable history={props.snapshot.history} />
    </View>
  );
}

function providerLabel(id: string): string {
  const map: Record<string, string> = {
    "market.efinance": "东方财富",
    "market.akshare": "AKShare",
    "market.sina": "新浪财经",
    "market.tencent": "腾讯财经",
    "market.tushare": "Tushare",
    "market.baostock": "BaoStock",
    "market.yfinance": "Yahoo Finance",
  };
  return map[id] ?? id.replace(/^market\./, "");
}

function providerErrorMessage(message: string | null | undefined): string {
  const text = (message ?? "").trim();
  if (!text) return "";
  const lower = text.toLowerCase();
  if (lower.includes("tls") || lower.includes("rustls") || lower.includes("close_notify")) return "连接中断（TLS 握手或证书异常）";
  if (lower.includes("timeout") || lower.includes("timed out")) return "请求超时";
  if (lower.includes("refused") || lower.includes("connect")) return "无法连接到行情源";
  if (lower.includes("peer closed")) return "对端关闭连接";
  return "行情源返回异常";
}

function capabilityLabel(key: string): string {
  const labels: Record<string, string> = {
    realtime_quote: "实时行情",
    daily_history: "历史日线",
    intraday: "分时数据",
    fundamentals: "财务基本面",
    news: "新闻资讯",
    portfolio: "组合持仓",
    screening: "智能选股",
    backtest: "历史回测",
  };
  return labels[key] ?? key;
}

function DataOverviewPanel() {
  const tick = signal(0);
  const overview = resource(tick, async (_t, { signal: abort }) => fetchDataOverview(abort));
  const capabilities = resource(tick, async (_t, { signal: abort }) => fetchDataCapabilities(abort));
  const error = () => overview.error() ?? capabilities.error();
  const data = (): DataOverview | null => overview() ?? capabilities() ?? null;
  const loading = () => (overview.loading() && !overview()) || (capabilities.loading() && !capabilities());

  return (
    <View class="gap-4">
      <If when={error()}>
        <If when={isServiceUnavailable(error())}>
          <DisabledAlert title="数据概览不可用" onRetry={() => { overview.refetch(); capabilities.refetch(); }} />
        </If>
        <If when={!isServiceUnavailable(error())}>
          <ErrorAlert title="无法加载数据概览" error={error()} onRetry={() => { overview.refetch(); capabilities.refetch(); }} />
        </If>
      </If>
      <If when={loading()}>
        <LoadingCard rows={4} label="正在加载数据概览" />
      </If>
      <If when={data() && !error()}>
        <View class="gap-3 rounded-(--radius-md) border border-border bg-card p-4">
          <View class="flex-row flex-wrap items-center justify-between gap-2">
            <Text class="text-sm font-semibold text-foreground" role="header" accessibilityLevel={2}>缓存与数据源</Text>
            <View class="flex-row flex-wrap gap-2">
              <Badge variant="secondary">缓存命中 {data()!.cache?.hits ?? 0}</Badge>
              <Badge variant="secondary">未命中 {data()!.cache?.misses ?? 0}</Badge>
            </View>
          </View>
          <Text class="text-xs text-muted-foreground">
            数据源顺序：{(data()!.provider_order ?? []).map(providerLabel).join(" → ") || "—"}
          </Text>
          <If when={(data()!.providers ?? []).length === 0}>
            <Text class="text-xs text-muted-foreground">当前没有已注册的行情数据源。</Text>
          </If>
          <Each of={data()!.providers ?? []} key={(provider) => provider.id}>
            {(provider) => (
              <View class="flex-row flex-wrap items-center gap-2 border-t border-border pt-2">
                <Badge variant={provider().healthy ? "success" : "warning"} presentation="dot">{providerLabel(provider().id)}</Badge>
                <Text class="text-xs text-foreground">{provider().healthy ? "健康" : "异常"}</Text>
                <Text class="text-xs text-muted-foreground">{provider().enabled ? "已启用" : "已禁用"}</Text>
                <Text class="font-mono text-xs text-muted-foreground">
                  {provider().latency_ms !== null && provider().latency_ms !== undefined ? `${provider().latency_ms} ms` : "延迟 —"}
                </Text>
                <If when={provider().last_error}>
                  <Text class="min-w-[120px] flex-1 text-xs text-destructive">
                    启动失败：{providerErrorMessage(provider().last_error)}
                  </Text>
                  <Accordion value={[]} class="w-full">
                    <AccordionItem value={`err-${provider().id}`}>
                      <AccordionTrigger>技术详情</AccordionTrigger>
                      <AccordionPanel>
                        <Text class="select-text font-mono text-xs text-muted-foreground">{provider().last_error}</Text>
                      </AccordionPanel>
                    </AccordionItem>
                  </Accordion>
                </If>
              </View>
            )}
          </Each>
        </View>

        <View class="gap-3 rounded-(--radius-md) border border-border bg-card p-4">
          <Text class="text-sm font-semibold text-foreground" role="header" accessibilityLevel={2}>数据能力</Text>
          <View class="flex-row flex-wrap gap-2">
            <Each of={Object.entries(data()!.capabilities ?? {})} key={(entry) => entry[0]}>
              {(entry) => (
                <Badge variant={entry()[1] ? "success" : "secondary"}>
                  {capabilityLabel(entry()[0])} · {entry()[1] ? "支持" : "未支持"}
                </Badge>
              )}
            </Each>
          </View>
        </View>

        <View class="gap-3 rounded-(--radius-md) border border-border bg-card p-4">
          <Text class="text-sm font-semibold text-foreground" role="header" accessibilityLevel={2}>本地数据集</Text>
          <Each of={data()!.datasets ?? []} key={(dataset) => dataset.name}>
            {(dataset) => (
              <View class="flex-row flex-wrap items-center gap-2 border-t border-border pt-2">
                <Text class="w-[148px] font-mono text-xs text-foreground">{dataset().name}</Text>
                <Text class="font-mono text-xs text-muted-foreground">{dataset().rows} 行</Text>
                <If when={dataset().from_date || dataset().to_date}>
                  <Text class="text-xs text-muted-foreground">
                    {dataset().from_date || "—"} ~ {dataset().to_date || "—"}
                  </Text>
                </If>
              </View>
            )}
          </Each>
        </View>
      </If>
    </View>
  );
}

const INTEL_TYPE_ITEMS = [
  { value: "rss", title: "RSS" },
  { value: "atom", title: "Atom" },
  { value: "newsnow", title: "NewsNow" },
  { value: "search", title: "搜索" },
];

function IntelligencePanel() {
  const tick = signal(0);
  const sourceName = signal("");
  const sourceUrl = signal("");
  const sourceType = signal("rss");
  const sourceMarket = signal("cn");
  const creating = signal(false);
  const testing = signal(false);
  const testMessage = signal("");
  const searchQuery = signal("");
  const searching = signal(false);
  const searchResult = signal<IntelligenceSearchResult | null>(null);
  const searchError = signal("");
  const fetchingId = signal<number | null>(null);

  const sources = resource(tick, async (_t, { signal: abort }) => fetchIntelligenceSources({ page_size: 50 }, abort));
  const items = resource(tick, async (_t, { signal: abort }) => fetchIntelligenceItems({ page_size: 30 }, abort));
  const sourceList = (): IntelligenceSource[] => sources()?.items ?? [];
  const itemList = (): IntelligenceItem[] => items()?.items ?? [];

  const input = () => ({
    name: sourceName().trim(),
    url: sourceUrl().trim(),
    source_type: sourceType(),
    enabled: true,
    scope_type: "market",
    market: sourceMarket().trim() || "cn",
  });

  const testSource = async () => {
    const payload = input();
    if (!payload.name || !payload.url) {
      testMessage.set("请填写情报源名称与 URL");
      return;
    }
    testing.set(true);
    testMessage.set("");
    try {
      const result = await testIntelligenceSource(payload);
      testMessage.set(`连接测试成功，抓取到 ${result.fetched_count} 条样例`);
      toast("情报源测试成功", { kind: "success", description: `${result.fetched_count} 条` });
    } catch (err) {
      const message = errorMessage(err);
      testMessage.set(`连接测试失败：${message}`);
      toast("情报源测试失败", { kind: "error", description: message });
    } finally {
      testing.set(false);
    }
  };

  const createSource = async () => {
    const payload = input();
    if (!payload.name || !payload.url) {
      testMessage.set("请填写情报源名称与 URL");
      return;
    }
    creating.set(true);
    try {
      await createIntelligenceSource(payload);
      sourceName.set("");
      sourceUrl.set("");
      testMessage.set(`情报源已创建：${payload.name}`);
      toast("情报源已创建", { kind: "success", description: payload.name });
      sources.refetch();
    } catch (err) {
      toast("创建情报源失败", { kind: "error", description: errorMessage(err) });
    } finally {
      creating.set(false);
    }
  };

  const fetchSource = async (source: IntelligenceSource) => {
    fetchingId.set(source.id);
    try {
      const result = await fetchIntelligenceSource(source.id);
      const fetched = result.message || `抓取 ${result.fetched_count ?? 0} 条，新增 ${result.inserted_count ?? 0} 条`;
      testMessage.set(`${source.name} 抓取完成：${fetched}`);
      toast("情报源抓取完成", {
        kind: "success",
        description: fetched,
      });
      sources.refetch();
      items.refetch();
    } catch (err) {
      toast("抓取情报源失败", { kind: "error", description: errorMessage(err) });
    } finally {
      fetchingId.set(null);
    }
  };

  const search = async () => {
    const q = searchQuery().trim();
    if (!q) {
      searchError.set("请输入情报搜索关键词");
      return;
    }
    searching.set(true);
    searchError.set("");
    searchResult.set(null);
    try {
      searchResult.set(await searchIntelligence(q));
    } catch (err) {
      const message = isServiceUnavailable(err) ? "情报搜索服务不可用，请确认搜索 Provider 已配置" : errorMessage(err);
      searchError.set(message);
      toast("情报搜索失败", { kind: "error", description: message });
    } finally {
      searching.set(false);
    }
  };

  return (
    <View class="gap-4">
      <View class="gap-3 rounded-(--radius-md) border border-border bg-card p-4">
        <Text class="text-sm font-semibold text-foreground" role="header" accessibilityLevel={2}>新建情报源</Text>
        <View class="flex-row flex-wrap gap-2">
          <Input value={sourceName()} onChange={({ value }) => sourceName.set(value)} placeholder="名称，例如 财联社热门" accessibilityLabel="情报源名称" class="min-w-[180px] flex-1" />
          <Input value={sourceUrl()} onChange={({ value }) => sourceUrl.set(value)} placeholder="RSS / NewsNow 地址或搜索词" accessibilityLabel="情报源 URL" class="min-w-[220px] flex-[2]" />
          <Select items={INTEL_TYPE_ITEMS} value={sourceType()} onChange={({ value }) => { if (value) sourceType.set(value); }} accessibilityLabel="情报源类型" class="w-[128px]" />
          <Input value={sourceMarket()} onChange={({ value }) => sourceMarket.set(value)} placeholder="市场" accessibilityLabel="情报源市场" class="w-[96px]" />
        </View>
        <View class="flex-row flex-wrap items-center gap-2">
          <Button variant="outline" size="sm" loading={testing()} onPress={testSource} accessibilityLabel="测试情报源"><Text class="text-sm text-current">测试连接</Text></Button>
          <Button size="sm" loading={creating()} onPress={createSource} accessibilityLabel="创建情报源"><Text class="text-sm text-current">创建情报源</Text></Button>
          <If when={testMessage()}><Text class="text-xs text-muted-foreground">{testMessage()}</Text></If>
        </View>
      </View>

      <View class="gap-3 rounded-(--radius-md) border border-border bg-card p-4">
        <Text class="text-sm font-semibold text-foreground" role="header" accessibilityLevel={2}>情报源列表</Text>
        <If when={sources.error()}>
          <If when={isServiceUnavailable(sources.error())}>
            <DisabledAlert title="情报源不可用" onRetry={() => sources.refetch()} />
          </If>
          <If when={!isServiceUnavailable(sources.error())}>
            <ErrorAlert title="无法加载情报源" error={sources.error()} onRetry={() => sources.refetch()} />
          </If>
        </If>
        <If when={sources.loading() && !sources()}><LoadingCard rows={2} label="正在加载情报源" /></If>
        <If when={sources() && !sources.error() && sourceList().length === 0}>
          <Text class="text-xs text-muted-foreground">暂无情报源，可在上方创建。</Text>
        </If>
        <Each of={sourceList()} key={(source) => source.id}>
          {(source) => (
            <View class="flex-row flex-wrap items-center gap-2 border-t border-border pt-2">
              <Badge variant={source().enabled ? "success" : "secondary"}>{source().name}</Badge>
              <Badge variant="secondary">{source().source_type} · {source().market}</Badge>
              <Text class="min-w-[180px] flex-1 truncate text-xs text-muted-foreground">{source().url}</Text>
              <If when={source().last_status}><Text class="text-xs text-muted-foreground">状态 {source().last_status}</Text></If>
              <If when={source().last_error}><Text class="text-xs text-destructive">{source().last_error}</Text></If>
              <Button variant="outline" size="xs" loading={fetchingId() === source().id} onPress={() => fetchSource(source())} accessibilityLabel={`抓取情报源 ${source().name}`}>
                <Text class="text-xs text-current">抓取</Text>
              </Button>
            </View>
          )}
        </Each>
      </View>

      <View class="gap-3 rounded-(--radius-md) border border-border bg-card p-4">
        <Text class="text-sm font-semibold text-foreground" role="header" accessibilityLevel={2}>情报条目</Text>
        <If when={items.error()}>
          <If when={isServiceUnavailable(items.error())}>
            <DisabledAlert title="情报条目不可用" onRetry={() => items.refetch()} />
          </If>
          <If when={!isServiceUnavailable(items.error())}>
            <ErrorAlert title="无法加载情报条目" error={items.error()} onRetry={() => items.refetch()} />
          </If>
        </If>
        <If when={items.loading() && !items()}><LoadingCard rows={2} label="正在加载情报条目" /></If>
        <If when={items() && !items.error() && itemList().length === 0}>
          <Text class="text-xs text-muted-foreground">暂无情报条目，创建情报源并抓取后会显示在这里。</Text>
        </If>
        <Each of={itemList()} key={(item) => item.id}>
          {(item) => (
            <View class="gap-0.5 border-t border-border pt-2">
              <Text class="text-sm text-foreground">{item().title}</Text>
              <Text class="text-xs text-muted-foreground">
                {item().source_name || item().source_type} · {item().published_at || item().fetched_at || "时间未知"}
              </Text>
              <If when={item().summary}><Text class="text-xs text-muted-foreground">{item().summary}</Text></If>
            </View>
          )}
        </Each>
      </View>

      <View class="gap-3 rounded-(--radius-md) border border-border bg-card p-4">
        <Text class="text-sm font-semibold text-foreground" role="header" accessibilityLevel={2}>情报搜索</Text>
        <View class="flex-row flex-wrap gap-2">
          <Input value={searchQuery()} onChange={({ value }) => searchQuery.set(value)} onSubmit={search} placeholder="输入关键词，例如 贵州茅台" accessibilityLabel="情报搜索词" class="min-w-[200px] flex-1" />
          <Button size="sm" loading={searching()} onPress={search} accessibilityLabel="搜索情报"><Text class="text-sm text-current">搜索情报</Text></Button>
        </View>
        <If when={searchError()}><Text class="text-xs text-destructive">{searchError()}</Text></If>
        <If when={searchResult()}>
          <Text class="text-xs text-muted-foreground">
            Provider {searchResult()!.provider} · 共 {searchResult()!.count} 条
          </Text>
          <If when={searchResult()!.results.length === 0}><Text class="text-xs text-muted-foreground">未找到匹配的情报结果。</Text></If>
          <Each of={searchResult()!.results} key={(result) => result.url}>
            {(result) => (
              <View class="gap-0.5 border-t border-border pt-2">
                <Text class="text-sm text-foreground">{result().title}</Text>
                <Text class="text-xs text-muted-foreground">{result().source || result().provider || "搜索"} · {result().published_at || "时间未知"}</Text>
                <If when={result().snippet}><Text class="text-xs text-muted-foreground">{result().snippet}</Text></If>
              </View>
            )}
          </Each>
        </If>
      </View>
    </View>
  );
}

function metricText(metrics: Record<string, unknown> | undefined, key: string): string {
  const value = metrics?.[key];
  if (value === null || value === undefined) return "—";
  if (typeof value === "number" && key.includes("ratio")) return `${(value * 100).toFixed(2)}%`;
  if (typeof value === "object") return JSON.stringify(value);
  return String(value);
}

function SnapshotSummary(props: { snapshot: SentimentSnapshot }) {
  const snapshot = () => props.snapshot;
  return (
    <View class="gap-1 border-t border-border pt-2">
      <View class="flex-row flex-wrap items-center gap-2">
        <Text class="font-mono text-sm text-foreground">{snapshot().trade_date}</Text>
        <Badge variant={snapshot().quality_status === "ok" ? "success" : "secondary"}>{snapshot().quality_status || "未知质量"}</Badge>
      </View>
      <View class="flex-row flex-wrap gap-x-4 gap-y-1">
        <Text class="text-xs text-muted-foreground">上涨 {metricText(snapshot().metrics, "advancing_count")}</Text>
        <Text class="text-xs text-muted-foreground">下跌 {metricText(snapshot().metrics, "declining_count")}</Text>
        <Text class="text-xs text-muted-foreground">涨停 {metricText(snapshot().metrics, "limit_up_count")}</Text>
        <Text class="text-xs text-muted-foreground">上涨占比 {metricText(snapshot().metrics, "advancing_ratio")}</Text>
      </View>
      <If when={snapshot().narrative?.analysis}>
        <Text class="text-xs text-foreground">{snapshot().narrative?.analysis}</Text>
      </If>
    </View>
  );
}

function SentimentPanel() {
  const endDate = signal(new Date().toISOString().slice(0, 10));
  const tick = signal(0);
  const narrativeDate = signal("");
  const narrativeText = signal("");
  const saving = signal(false);
  const narrativeResult = signal<{ analysis?: string | null; next_day_watch?: string | null; risk_notes?: string | null } | null>(null);
  const narrativeError = signal("");

  const key = () => `${endDate()}|${tick()}`;
  const snapshots = resource(key, async (_k, { signal: abort }) =>
    fetchMarketSentimentSnapshots({ end_date: endDate(), limit: 30 }, abort),
  );
  const trend = resource(key, async (_k, { signal: abort }) =>
    fetchMarketSentimentTrend({ end_date: endDate(), limit: 30 }, abort),
  );
  const snapshotItems = (): SentimentSnapshot[] => snapshots()?.items ?? [];
  const error = () => snapshots.error() ?? trend.error();

  const generateNarrative = async () => {
    const date = narrativeDate().trim() || snapshotItems()[0]?.trade_date || endDate();
    if (!date) {
      narrativeError.set("请输入交易日期");
      return;
    }
    saving.set(true);
    narrativeError.set("");
    narrativeResult.set(null);
    try {
      const result = await createMarketSentimentNarrative({
        trade_date: date,
        ...(narrativeText().trim() ? { text: narrativeText().trim() } : {}),
        persist: true,
      });
      const fields = result.narrative ?? result.fields ?? null;
      narrativeResult.set(fields ?? { analysis: "叙述已生成" });
      toast("市场情绪叙述已生成", { kind: "success" });
      snapshots.refetch();
    } catch (err) {
      const message = errorMessage(err);
      narrativeError.set(message);
      toast("生成情绪叙述失败", { kind: "error", description: message });
    } finally {
      saving.set(false);
    }
  };

  return (
    <View class="gap-4">
      <View class="flex-row flex-wrap items-end gap-2 rounded-(--radius-md) border border-border bg-card p-3">
        <Field class="min-w-[180px] flex-1">
          <FieldLabel><Text>截止日期</Text></FieldLabel>
          <Input value={endDate()} onChange={({ value }) => endDate.set(value)} placeholder="YYYY-MM-DD" accessibilityLabel="情绪截止日期" />
        </Field>
        <Button size="sm" onPress={() => tick.set(tick() + 1)} accessibilityLabel="加载市场情绪"><Text class="text-sm text-current">加载市场情绪</Text></Button>
      </View>

      <If when={error()}>
        <If when={isServiceUnavailable(error())}>
          <DisabledAlert title="市场情绪不可用" onRetry={() => { snapshots.refetch(); trend.refetch(); }} />
        </If>
        <If when={!isServiceUnavailable(error())}>
          <ErrorAlert title="无法加载市场情绪" error={error()} onRetry={() => { snapshots.refetch(); trend.refetch(); }} />
        </If>
      </If>
      <If when={(snapshots.loading() && !snapshots()) || (trend.loading() && !trend())}>
        <LoadingCard rows={3} label="正在加载市场情绪" />
      </If>

      <If when={snapshots() && !snapshots.error()}>
        <View class="gap-3 rounded-(--radius-md) border border-border bg-card p-4">
          <Text class="text-sm font-semibold text-foreground" role="header" accessibilityLevel={2}>情绪快照</Text>
          <If when={snapshotItems().length === 0}><Text class="text-xs text-muted-foreground">暂无市场情绪快照。</Text></If>
          <Each of={snapshotItems()} key={(item) => item.trade_date}>
            {(item) => <SnapshotSummary snapshot={item()} />}
          </Each>
        </View>
      </If>

      <If when={trend() && !trend.error()}>
        <View class="gap-3 rounded-(--radius-md) border border-border bg-card p-4">
          <View class="flex-row flex-wrap items-center justify-between gap-2">
            <Text class="text-sm font-semibold text-foreground" role="header" accessibilityLevel={2}>情绪趋势</Text>
            <Badge variant="secondary">窗口 {trend()!.window_sessions ?? trend()!.items.length} 个交易日</Badge>
          </View>
          <Text class="text-xs text-muted-foreground">
            交易日：{(trend()!.session_dates ?? trend()!.items.map((item) => item.trade_date)).join("、") || "—"}
          </Text>
          <If when={trend()!.missing_dates && trend()!.missing_dates!.length > 0}>
            <Text class="text-xs text-warning">缺失日期：{trend()!.missing_dates!.join("、")}</Text>
          </If>
          <Each of={trend()!.items} key={(item) => item.trade_date}>
            {(item) => (
              <View class="flex-row flex-wrap items-center gap-x-4 gap-y-1 border-t border-border pt-2">
                <Text class="font-mono text-xs text-foreground">{item().trade_date}</Text>
                <Text class="text-xs text-muted-foreground">上涨 {metricText(item().metrics, "advancing_count")}</Text>
                <Text class="text-xs text-muted-foreground">下跌 {metricText(item().metrics, "declining_count")}</Text>
                <Text class="text-xs text-muted-foreground">涨停 {metricText(item().metrics, "limit_up_count")}</Text>
              </View>
            )}
          </Each>
        </View>
      </If>

      <View class="gap-3 rounded-(--radius-md) border border-border bg-card p-4">
        <Text class="text-sm font-semibold text-foreground" role="header" accessibilityLevel={2}>生成情绪叙述</Text>
        <View class="flex-row flex-wrap gap-2">
          <Input value={narrativeDate()} onChange={({ value }) => narrativeDate.set(value)} placeholder="交易日期 YYYY-MM-DD" accessibilityLabel="叙述交易日期" class="min-w-[160px] flex-1" />
          <Input value={narrativeText()} onChange={({ value }) => narrativeText.set(value)} placeholder="可选：输入叙述文本，留空由服务端生成" accessibilityLabel="情绪叙述文本" class="min-w-[220px] flex-[2]" />
          <Button size="sm" loading={saving()} onPress={generateNarrative} accessibilityLabel="生成情绪叙述"><Text class="text-sm text-current">生成叙述</Text></Button>
        </View>
        <If when={narrativeError()}><Text class="text-xs text-destructive">{narrativeError()}</Text></If>
        <If when={narrativeResult()}>
          <View class="gap-1 border-t border-border pt-2">
            <Text class="text-xs text-foreground">分析：{narrativeResult()!.analysis || "—"}</Text>
            <Text class="text-xs text-muted-foreground">次日观察：{narrativeResult()!.next_day_watch || "—"}</Text>
            <Text class="text-xs text-muted-foreground">风险提示：{narrativeResult()!.risk_notes || "—"}</Text>
          </View>
        </If>
      </View>
    </View>
  );
}

export function DataPage(props: { refreshTick?: number }) {
  const tab = signal("market");
  const codeInput = signal("600519");
  const code = signal("600519");
  const days = signal("30");
  const validation = signal("");
  const refreshTick = signal(0);

  const source = () => `${code()}|${days()}|${refreshTick()}|${props.refreshTick ?? 0}`;
  const snapshot = resource(source, async (key, { signal: abort }) => {
    const [stockCode, dayValue] = key.split("|");
    return fetchMarketSnapshot(stockCode, Number(dayValue), abort);
  });

  const submit = () => {
    const value = codeInput().trim();
    if (!value || value.length > 32) {
      validation.set("请输入有效的股票代码（例如 600519、HK00700、AAPL）");
      return;
    }
    validation.set("");
    code.set(value);
    refreshTick.set(refreshTick() + 1);
  };

  const retry = () => refreshTick.set(refreshTick() + 1);

  return (
    <Scroll class="flex-1 min-h-0" contentClass="gap-4 p-4 md:p-6">
      <PageHeader
        title="数据中心"
        description="查询实时行情与历史日线，验证数据源、缓存与降级链路。"
      />

      <Tabs value={tab()} onChange={({ value }) => tab.set(value)} class="min-h-0">
        <TabsList variant="line" size="sm" accessibilityLabel="数据中心视图">
          <TabsTrigger value="market">行情查询</TabsTrigger>
          <TabsTrigger value="overview">数据概览</TabsTrigger>
          <TabsTrigger value="intelligence">情报</TabsTrigger>
          <TabsTrigger value="sentiment">市场情绪</TabsTrigger>
        </TabsList>
        <TabsContent value="overview" class="min-w-0 pt-3"><DataOverviewPanel /></TabsContent>
        <TabsContent value="intelligence" class="min-w-0 pt-3"><IntelligencePanel /></TabsContent>
        <TabsContent value="sentiment" class="min-w-0 pt-3"><SentimentPanel /></TabsContent>
        <TabsContent value="market" class="min-w-0 gap-4 pt-3">
      <View class="flex-row flex-wrap items-end gap-2 rounded-(--radius-md) border border-border bg-card p-3">
        <Field class="min-w-[184px] flex-1" invalid={validation().length > 0}>
          <FieldLabel>
            <Text>股票代码</Text>
          </FieldLabel>
          <Input
            value={codeInput()}
            onChange={({ value }) => codeInput.set(value)}
            onSubmit={submit}
            placeholder="例如 600519、HK00700、AAPL"
            accessibilityLabel="数据中心股票代码"
            cleanable={true}
          />
          <FieldError>{validation()}</FieldError>
        </Field>
        <Field class="w-[132px]">
          <FieldLabel>
            <Text>历史区间</Text>
          </FieldLabel>
          <Select
            items={DAY_OPTIONS}
            value={days()}
            onChange={(event) => {
              if (event.value !== null) days.set(event.value);
            }}
            accessibilityLabel="历史区间"
          />
        </Field>
        <Button onPress={submit} loading={snapshot.state() === "pending" || snapshot.state() === "refreshing"}>
          <Icon icon={Search} size={16} class="text-current" />
          <Text class="text-sm text-current">查询行情</Text>
        </Button>
        <Button variant="outline" iconOnly accessibilityLabel="刷新行情" onPress={() => snapshot.refetch()} disabled={snapshot.state() === "pending"}>
          <Icon icon={RefreshCw} size={16} />
        </Button>
      </View>

      <View class="flex-row flex-wrap items-center gap-2">
        <Text class="text-xs text-muted-foreground">快捷查询</Text>
        <Each of={["600519", "000001", "300750", "HK00700", "AAPL"] as const} key={(item) => item}>
          {(item) => (
            <Button
              variant="ghost"
              size="xs"
              onPress={() => {
                codeInput.set(item());
                code.set(item());
                validation.set("");
                refreshTick.set(refreshTick() + 1);
              }}
            >
              <Text class="font-mono text-xs text-current">{item()}</Text>
            </Button>
          )}
        </Each>
      </View>

      <If when={snapshot.error()}>
        <ErrorAlert title="无法加载行情数据" error={snapshot.error()} onRetry={retry} />
      </If>
      <If when={snapshot.loading() && !snapshot()}>
        <LoadingCard rows={4} label="正在加载行情" />
      </If>
      <If when={snapshot() && snapshot()!.history.data.length === 0}>
        <HistoryEmpty onRetry={retry} />
      </If>
      <If when={snapshot() && snapshot()!.history.data.length > 0}>
        <SnapshotBody snapshot={snapshot()!} days={Number(days())} />
      </If>

      <View class="flex-row flex-wrap items-center gap-2">
        <Badge variant="secondary">API · /api/v1/stocks/{code()}/quote</Badge>
        <Badge variant="secondary">API · /api/v1/stocks/{code()}/history</Badge>
        <Badge variant="secondary">缓存 · SQLite stock_daily</Badge>
      </View>
        </TabsContent>
      </Tabs>
    </Scroll>
  );
}
