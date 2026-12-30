import { Scroll, Text, View, resource, signal } from "nsh";
import { Icon } from "nsh-icon";
import {
  Database,
  RefreshCw,
  Search,
} from "nsh-icon-lucide";
import {
  Badge,
  Button,
  Field,
  FieldError,
  FieldLabel,
  Input,
  Select,
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "nsh-ui";
import {
  type MarketSnapshot,
  type StockHistory,
  type StockQuote,
  fetchMarketSnapshot,
} from "./api";
import { EmptyState as SharedEmptyState, ErrorAlert, LoadingCard, PageHeader, SignedNumber } from "./components";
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

export function DataPage(props: { refreshTick?: number }) {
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
        badge={<Badge variant="secondary" presentation="dot">Rust Provider · SQLite Cache</Badge>}
      />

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
    </Scroll>
  );
}
