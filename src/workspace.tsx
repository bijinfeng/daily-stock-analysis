import { Scroll, Text, View, signal, type JSX } from "nsh";
import { Icon } from "nsh-icon";
import {
  Activity,
  Calendar,
  ChartCandlestick,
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
  Tooltip,
  toast,
} from "nsh-ui";
import { RightContextPanel } from "./chrome";

interface MarketIndex {
  name: string;
  code: string;
  value: string;
  change: string;
  direction: "up" | "down";
  icon: string;
  note: string;
}

interface WatchItem {
  name: string;
  code: string;
  market: string;
  price: string;
  change: string;
  direction: "up" | "down";
  signal: string;
  signalShort: string;
  signalTone: "success" | "warning" | "info" | "secondary";
}

const MARKET_ITEMS: MarketIndex[] = [
  { name: "上证指数", code: "000001", value: "3,482.26", change: "+0.68%", direction: "up", icon: ChartLine, note: "5,240 亿" },
  { name: "恒生指数", code: "HSI", value: "23,612.48", change: "-0.34%", direction: "down", icon: ChartCandlestick, note: "1,860 亿" },
  { name: "纳斯达克", code: "IXIC", value: "20,412.03", change: "+1.12%", direction: "up", icon: Activity, note: "科技领涨" },
];

const WATCH_ITEMS: WatchItem[] = [
  { name: "贵州茅台", code: "600519", market: "沪市", price: "1,482.60", change: "+1.26%", direction: "up", signal: "关注机会", signalShort: "关注", signalTone: "success" },
  { name: "腾讯控股", code: "00700", market: "港股", price: "418.20", change: "-0.58%", direction: "down", signal: "观察", signalShort: "观察", signalTone: "secondary" },
  { name: "英伟达", code: "NVDA", market: "美股", price: "138.42", change: "+2.14%", direction: "up", signal: "关注机会", signalShort: "关注", signalTone: "success" },
  { name: "宁德时代", code: "300750", market: "深市", price: "268.35", change: "-1.02%", direction: "down", signal: "注意风险", signalShort: "风险", signalTone: "warning" },
];

const RECENT_ANALYSES = [
  { name: "贵州茅台", code: "600519", status: "已完成", tone: "success" as const, time: "今天 15:12", result: "82 分 · 建议观察" },
  { name: "英伟达", code: "NVDA", status: "已完成", tone: "success" as const, time: "今天 14:48", result: "76 分 · 关注机会" },
  { name: "宁德时代", code: "300750", status: "排队中", tone: "warning" as const, time: "今天 14:40", result: "等待工作流资源" },
  { name: "腾讯控股", code: "00700", status: "已完成", tone: "success" as const, time: "昨天 16:05", result: "68 分 · 持续观察" },
];

function DirectionText(props: { direction: "up" | "down"; change: string; size?: "sm" | "lg" }) {
  const numeric = () => Number.parseFloat(props.change.replace(/[^0-9.+-]/g, ""));
  const direction = () => (Number.isFinite(numeric()) && numeric() !== 0 ? (numeric() > 0 ? "up" : "down") : props.direction);
  const color = () => (direction() === "up" ? "text-up" : "text-down");
  const icon = () => (direction() === "up" ? TrendingUp : TrendingDown);
  const cls = () => `${color()} ${props.size === "lg" ? "text-base" : "text-sm"} font-medium tabular-nums`;
  return (
    <View class="flex-row items-center justify-end gap-1">
      <Icon icon={icon()} size={props.size === "lg" ? 16 : 14} class={color()} />
      <Text class={cls()}>{props.change.includes("%") ? props.change : `${direction() === "up" ? "+" : "-"}${props.change}`}</Text>
    </View>
  );
}

function SectionHeader(props: { title: string; meta?: string; action?: JSX.Element }) {
  return (
    <View class="flex-row items-center justify-between gap-3">
      <View class="min-w-0 flex-row items-baseline gap-2">
        <Text class="text-sm font-semibold text-foreground" role="header" accessibilityLevel={2}>{props.title}</Text>
        <If when={props.meta}>
          <Text class="truncate text-xs text-muted-foreground">{props.meta}</Text>
        </If>
      </View>
      {props.action}
    </View>
  );
}

function AttentionList(props: { onOpen: () => void; onRunScan: () => void }) {
  return (
    <ItemGroup class="overflow-hidden rounded-(--radius-md) border border-border bg-card">
      <Item size="sm" variant="default">
        <ItemMedia variant="icon">
          <Icon icon={CircleAlert} size={16} class="text-warning" />
        </ItemMedia>
        <ItemContent>
          <ItemTitle>宁德时代分析任务仍在排队</ItemTitle>
          <ItemDescription>工作流尚未分配执行资源，可重新触发或稍后自动重试。</ItemDescription>
        </ItemContent>
        <ItemActions>
          <Button variant="outline" size="xs" onPress={props.onRunScan}>重试</Button>
        </ItemActions>
      </Item>
      <View class="h-px bg-border" />
      <Item size="sm" variant="default">
        <ItemMedia variant="icon">
          <Icon icon={Star} size={16} class="text-info" />
        </ItemMedia>
        <ItemContent>
          <ItemTitle>3 只自选刷新了价格提醒</ItemTitle>
          <ItemDescription>贵州茅台突破 1,470；英伟达单日涨幅超过 2%。</ItemDescription>
        </ItemContent>
        <ItemActions>
          <Button variant="ghost" size="xs" iconOnly accessibilityLabel="查看提醒" tooltip={<Tooltip>查看提醒</Tooltip>}>
            <Icon icon={ChevronRight} size={14} />
          </Button>
        </ItemActions>
      </Item>
      <View class="h-px bg-border" />
      <Item size="sm" variant="default">
        <ItemMedia variant="icon">
          <Icon icon={Calendar} size={16} class="text-muted-foreground" />
        </ItemMedia>
        <ItemContent>
          <ItemTitle>今日收盘复盘已就绪</ItemTitle>
          <ItemDescription>覆盖 A 股、港股与美股，共更新 12 条核心信号。</ItemDescription>
        </ItemContent>
        <ItemActions>
          <Button variant="ghost" size="xs" onPress={props.onOpen}>查看</Button>
        </ItemActions>
      </Item>
    </ItemGroup>
  );
}

function QuickAnalysis(props: { query: string; submitMessage: string; onQuery: (value: string) => void; onSubmit: () => void; onPick: (value: string) => void }) {
  return (
    <Card class="border-border bg-card shadow-none">
      <CardHeader class="gap-1">
        <CardTitle class="text-sm">快速分析</CardTitle>
        <CardDescription class="text-xs">输入代码或名称，创建一条新的研究任务。</CardDescription>
      </CardHeader>
      <CardContent class="gap-3">
        <View class="flex-row items-end gap-2">
          <View class="min-w-0 flex-1 gap-1">
            <Text class="text-xs font-medium text-muted-foreground">股票代码 / 名称</Text>
            <Input
              value={props.query}
              onChange={({ value }) => props.onQuery(value)}
              onSubmit={() => props.onSubmit()}
              placeholder="例如 600519、AAPL 或 腾讯控股"
              accessibilityLabel="股票代码或名称"
              cleanable={true}
            />
          </View>
          <Button onPress={props.onSubmit}>
            <Icon icon={Plus} size={16} />
            <Text class="text-sm text-current">创建分析</Text>
          </Button>
        </View>
        <View class="flex-row flex-wrap items-center gap-2">
          <Text class="text-xs text-muted-foreground">最近</Text>
          <Each of={["贵州茅台", "腾讯控股", "NVDA"] as const} key={(name) => name}>
            {(name) => (
              <Button variant="ghost" size="xs" onPress={() => props.onPick(name())}>
                <Text class="text-xs text-current">{name()}</Text>
              </Button>
            )}
          </Each>
        </View>
        <If when={props.submitMessage}>
          <View class="flex-row items-center gap-1.5 rounded-(--radius-sm) bg-success-soft px-2 py-1.5">
            <Icon icon={CircleCheck} size={14} class="text-success" />
            <Text class="text-xs text-success">{props.submitMessage}</Text>
          </View>
        </If>
      </CardContent>
    </Card>
  );
}

function MarketOverview() {
  return (
    <View class="gap-2">
      <SectionHeader title="市场概览" meta="示例数据 · 已收盘" />
      <View class="gap-0 overflow-hidden rounded-(--radius-md) border border-border bg-card">
        <Each of={MARKET_ITEMS} key={(item) => item.code}>
          {(item) => (
            <View class="min-h-16 flex-row items-center gap-3 border-b border-border px-3 py-2 last:border-b-0">
              <View class="size-8 shrink-0 items-center justify-center rounded-(--radius-sm) bg-muted">
                <Icon icon={item().icon} size={16} class="text-muted-foreground" />
              </View>
              <View class="min-w-0 flex-1 gap-0.5">
                <Text class="truncate text-sm font-medium text-foreground">{item().name}</Text>
                <Text class="font-mono text-xs text-muted-foreground">{item().code} · {item().note}</Text>
              </View>
              <View class="items-end gap-0.5">
                <Text class="font-mono text-base font-semibold tabular-nums text-foreground">{item().value}</Text>
                <DirectionText direction={item().direction} change={item().change} />
              </View>
            </View>
          )}
        </Each>
      </View>
    </View>
  );
}

const WATCH_COL = {
  name: "w-[112px] flex-none px-3",
  price: "w-[84px] flex-none items-end px-2",
  change: "w-[86px] flex-none items-end px-2",
  signal: "w-[64px] flex-none px-2",
  action: "w-[32px] flex-none items-end px-1",
};

function WatchlistTable(props: { onPick: (name: string) => void }) {
  return (
    <View class="gap-2">
      <SectionHeader
        title="重点自选"
        meta="红涨绿跌 · 共 12 只"
        action={
          <Button variant="ghost" size="xs" onPress={() => toast("已打开自选列表（静态预览）", { kind: "info" })}>
            <Icon icon={Plus} size={14} class="text-current" />
            <Text class="text-xs text-current">添加自选</Text>
          </Button>
        }
      />
      <View class="overflow-hidden rounded-(--radius-md) border border-border bg-card">
        <Table size="sm" accessibilityLabel="重点自选股票">
          <TableHeader>
            <TableRow>
              <TableHead class={WATCH_COL.name}>股票</TableHead>
              <TableHead class={WATCH_COL.price}>最新价</TableHead>
              <TableHead class={WATCH_COL.change}>涨跌幅</TableHead>
              <TableHead class={WATCH_COL.signal}>信号</TableHead>
              <TableHead class={WATCH_COL.action} />
            </TableRow>
          </TableHeader>
          <TableBody>
            <Each of={WATCH_ITEMS} key={(item) => item.code}>
              {(item) => (
                <TableRow>
                  <TableCell class={WATCH_COL.name}>
                    <View class="min-w-0 flex-row items-center gap-2">
                      <View class="min-w-0 flex-1 gap-0">
                        <Text class="truncate text-sm font-medium text-foreground">{item().name}</Text>
                        <Text class="truncate font-mono text-xs text-muted-foreground">{item().code} · {item().market}</Text>
                      </View>
                    </View>
                  </TableCell>
                  <TableCell class={WATCH_COL.price}>
                    <Text class="font-mono text-sm tabular-nums text-foreground">{item().price}</Text>
                  </TableCell>
                  <TableCell class={WATCH_COL.change}>
                    <DirectionText direction={item().direction} change={item().change} />
                  </TableCell>
                  <TableCell class={WATCH_COL.signal}>
                    <Badge variant={item().signalTone} presentation="dot">{item().signalShort}</Badge>
                  </TableCell>
                  <TableCell class={WATCH_COL.action}>
                    <Button variant="ghost" iconOnly size="xs" accessibilityLabel={`分析${item().name}`} onPress={() => props.onPick(item().name)}>
                      <Icon icon={ChevronRight} size={14} />
                    </Button>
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

function RecentAnalyses(props: { onAnalyze: (name: string) => void }) {
  return (
    <View class="gap-2">
      <SectionHeader title="最近分析" meta="本地记录" />
      <View class="rounded-(--radius-md) border border-border bg-card">
        <Each of={RECENT_ANALYSES} key={(item) => `${item.code}-${item.time}`}>
          {(item) => (
            <View class="min-h-12 flex-row items-center gap-3 border-b border-border px-3 py-2 last:border-b-0">
              <View class="size-7 shrink-0 items-center justify-center rounded-(--radius-sm) bg-muted">
                <Icon icon={FlaskConical} size={14} class="text-muted-foreground" />
              </View>
              <View class="min-w-0 flex-1 gap-0">
                <Text class="truncate text-sm font-medium text-foreground">{item().name} <Text class="font-mono text-xs font-normal text-muted-foreground">{item().code}</Text></Text>
                <Text class="truncate text-xs text-muted-foreground">{item().result}</Text>
              </View>
              <View class="items-end gap-0.5">
                <Badge variant={item().tone} presentation="dot">{item().status}</Badge>
                <Text class="text-xs text-muted-foreground">{item().time}</Text>
              </View>
              <Button variant="ghost" iconOnly size="xs" accessibilityLabel={`查看${item().name}分析`} onPress={() => props.onAnalyze(item().name)}>
                <Icon icon={ChevronRight} size={14} />
              </Button>
            </View>
          )}
        </Each>
      </View>
    </View>
  );
}

export function HomePage(props: {
  query: string;
  submitMessage: string;
  onQuery: (value: string) => void;
  onSubmit: () => void;
  onPick: (value: string) => void;
  onOpenAgent: () => void;
  onRunScan: () => void;
}) {
  const tab = signal("overview");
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
            <Badge variant="secondary" presentation="dot">示例数据</Badge>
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
                <View class="gap-2">
                  <SectionHeader title="需要处理" meta="3 项等待关注" />
                  <AttentionList onOpen={props.onOpenAgent} onRunScan={props.onRunScan} />
                </View>

                <View class="flex-row flex-wrap gap-4">
                  <View class="min-w-80 flex-[1.3] gap-4">
                    <MarketOverview />
                    <QuickAnalysis
                      query={props.query}
                      submitMessage={props.submitMessage}
                      onQuery={props.onQuery}
                      onSubmit={props.onSubmit}
                      onPick={props.onPick}
                    />
                  </View>
                  <View class="min-w-[392px] flex-1">
                    <WatchlistTable onPick={props.onPick} />
                  </View>
                </View>

                <RecentAnalyses onAnalyze={props.onPick} />
              </Scroll>
            </View>
            <RightContextPanel />
          </View>
        </TabsContent>

        <TabsContent value="signals" class="flex-1 min-h-0">
          <View class="min-h-0 flex-1 flex-row">
            <View class="min-w-0 flex-1">
              <Scroll class="flex-1 min-h-0" contentClass="gap-4 p-4">
                <Text class="text-xl font-semibold text-foreground" role="header" accessibilityLevel={1}>今日决策信号</Text>
                <Text class="text-sm text-muted-foreground">按评分、置信度和价格方向汇总的示例信号。</Text>
                <View class="gap-0 overflow-hidden rounded-(--radius-md) border border-border bg-card">
                  <Each of={WATCH_ITEMS} key={(item) => item.code}>
                    {(item) => (
                      <View class="min-h-14 flex-row items-center gap-3 border-b border-border px-3 last:border-b-0">
                        <Text class="w-20 shrink-0 font-mono text-xs text-muted-foreground">{item().code}</Text>
                        <Text class="min-w-24 flex-1 text-sm font-medium text-foreground">{item().name}</Text>
                        <Badge variant={item().signalTone}>{item().signal}</Badge>
                        <DirectionText direction={item().direction} change={item().change} />
                        <Button variant="ghost" size="xs" onPress={() => props.onPick(item().name)}>分析</Button>
                      </View>
                    )}
                  </Each>
                </View>
              </Scroll>
            </View>
            <RightContextPanel />
          </View>
        </TabsContent>

        <TabsContent value="tasks" class="flex-1 min-h-0">
          <View class="min-h-0 flex-1 flex-row">
            <View class="min-w-0 flex-1">
              <Scroll class="flex-1 min-h-0" contentClass="gap-4 p-4">
                <Text class="text-xl font-semibold text-foreground" role="header" accessibilityLevel={1}>分析任务</Text>
                <Text class="text-sm text-muted-foreground">当前仅展示静态任务状态，接入插件执行器后将实时更新。</Text>
                <RecentAnalyses onAnalyze={props.onPick} />
              </Scroll>
            </View>
            <RightContextPanel />
          </View>
        </TabsContent>
      </Tabs>
    </View>
  );
}
