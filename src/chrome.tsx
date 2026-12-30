import { Image, Scroll, Text, View, signal, windowSize, type JSX } from "nsh";
import { Head } from "nsh/web";
import { Icon } from "nsh-icon";
import {
  Activity,
  BellRing,
  Bot,
  Briefcase,
  ChevronRight,
  CircleAlert,
  CircleCheck,
  Database,
  Ellipsis,
  Gauge,
  History,
  LayoutDashboard,
  ListFilter,
  Menu,
  Moon,
  Monitor,
  Plus,
  RefreshCw,
  Search,
  Settings,
  ShieldCheck,
  Sparkles,
  Sun,
  Wifi,
} from "nsh-icon-lucide";
import {
  Badge,
  Button,
  Input,
  Progress,
  Sheet,
  SheetClose,
  SheetContent,
  SheetFooter,
  ToggleGroup,
  ToggleGroupItem,
  Tooltip,
  toast,
} from "nsh-ui";
import brandIcon from "../assets/icon.svg";
import { ROUTE_TITLES, NAV_SECTIONS, type NavIcon, type RouteId } from "./routes";
import { mobileNavOpen, navigate, route, setMobileNavOpen } from "./router";
import { appearance, setAppearance } from "./store";
import { Contract } from "dsa-native";

const NATIVE_SUMMARY = Contract.summary();
const NATIVE_NAVIGATION = Contract.navigation();
const NAV_LABELS: Record<string, string> = Object.fromEntries(
  Object.entries(NATIVE_NAVIGATION).map(([id, value]) => [id, value[0] ?? id]),
);

const NAV_ICONS = {
  dashboard: LayoutDashboard,
  bot: Sparkles,
  "list-filter": ListFilter,
  briefcase: Briefcase,
  activity: Activity,
  history: History,
  bell: BellRing,
  database: Database,
  gauge: Gauge,
  settings: Settings,
  sparkles: Sparkles,
} as const satisfies Record<NavIcon, string>;

function Brand() {
  return (
    <View class="flex-row items-center gap-2.5">
      <Image src={brandIcon} class="size-7 rounded-(--radius-sm)" style={{ objectFit: "contain" }} />
      <View class="min-w-0 gap-0">
        <Text class="truncate text-sm font-semibold text-sidebar-foreground">股票智能分析</Text>
        <Text class="truncate text-xs text-muted-foreground">Decision Workspace</Text>
      </View>
    </View>
  );
}

function navLabel(id: string, fallback: string) {
  return NAV_LABELS[id] ?? fallback;
}

function SidebarNav() {
  const active = () => route();
  return (
    <View class="flex-1 gap-4 overflow-hidden">
      <View class="gap-2 px-3 pt-4">
        <Brand />
        <Button
          variant="outline"
          size="sm"
          onPress={() => toast("全局搜索暂为静态预览", { kind: "info" })}
          class="w-full justify-start bg-card/70 px-2 text-muted-foreground"
        >
          <Icon icon={Search} size={14} class="text-current" />
          <Text class="flex-1 text-left text-sm text-muted-foreground">搜索股票、代码或命令</Text>
        </Button>
      </View>

      <Scroll class="flex-1 min-h-0" contentClass="gap-5 px-2 pb-3">
        <Each of={NAV_SECTIONS} key={(section) => section.id}>
          {(section) => (
            <View class="gap-1">
              <Text class="px-2 pb-1 text-xs font-medium text-muted-foreground">{section().titleKey === "nav.section.research" ? "研究" : section().titleKey === "nav.section.portfolio" ? "组合" : "系统"}</Text>
              <Each of={section().items} key={(item) => item.id}>
                {(item) => {
                  const current = () => item().id === active();
                  return (
                    <Button
                      variant="ghost"
                      size="sm"
                      selected={current()}
                      onPress={() => navigate(item().id)}
                      accessibilityLabel={item().labelKey === "nav.home" ? "今日概览" : item().labelKey === "nav.agent" ? "策略问股" : item().labelKey === "nav.screener" ? "智能选股" : item().labelKey === "nav.holdings" ? "真实持仓" : item().labelKey === "nav.signals" ? "决策信号" : item().labelKey === "nav.backtest" ? "历史回测" : item().labelKey === "nav.alerts" ? "提醒" : item().labelKey === "nav.data" ? "数据中心" : item().labelKey === "nav.usage" ? "Token 用量" : item().labelKey === "nav.settings" ? "系统设置" : "组件画廊"}
                      class="w-full justify-start gap-2.5 px-2 text-sidebar-foreground hover:bg-sidebar-accent/60 hover:text-sidebar-accent-foreground selected:bg-sidebar-accent selected:text-sidebar-accent-foreground"
                    >
                      <Icon
                        icon={NAV_ICONS[item().icon as NavIcon]}
                        size={16}
                        class={current() ? "shrink-0 text-sidebar-accent-foreground" : "shrink-0 text-muted-foreground"}
                      />
                      <Text class="flex-1 truncate text-left text-sm text-current">
                        {navLabel(item().id, "今日概览")}
                      </Text>
                      <If when={item().id === "alerts"}>
                        <Badge variant="warning" class="px-1.5 py-0 text-xs tabular-nums">2</Badge>
                      </If>
                    </Button>
                  );
                }}
              </Each>
            </View>
          )}
        </Each>
      </Scroll>

      <View class="gap-2 border-t border-sidebar-border p-3">
        <Button
          variant="outline"
          size="sm"
          onPress={() => toast("插件中心已纳入下一阶段", { kind: "info" })}
          class="w-full justify-start bg-card/70 text-sidebar-foreground"
        >
          <Icon icon={Bot} size={16} class="text-current" />
          <Text class="flex-1 text-left text-sm text-current">插件中心</Text>
          <Badge variant="secondary">即将支持</Badge>
        </Button>
        <View class="flex-row items-center justify-between px-1">
          <Text class="text-xs text-muted-foreground">v0.1 Preview</Text>
          <Badge variant="secondary" presentation="dot">本地模式</Badge>
        </View>
      </View>
    </View>
  );
}

const APPEARANCES = [
  { value: "system", label: "跟随系统", icon: Monitor },
  { value: "light", label: "浅色", icon: Sun },
  { value: "dark", label: "深色", icon: Moon },
] as const;

const searchQuery = signal("");

function WindowDragArea() {
  return <View class="flex-1" />;
}

function TopBar(props: { onRefresh: () => void; refreshing: boolean }) {
  const compact = () => windowSize().width < 1050;
  return (
    <View class="h-12 shrink-0 flex-row items-center gap-3 border-b border-border bg-background px-3 md:px-4">
      <If when={compact()}>
        <Sheet
          open={mobileNavOpen()}
          onOpenChange={({ open }) => setMobileNavOpen(open)}
          trigger={<Button variant="ghost" iconOnly accessibilityLabel="打开导航"><Icon icon={Menu} size={16} /></Button>}
        >
          <SheetContent side="left" class="w-72 bg-sidebar p-0 text-sidebar-foreground" closeButton={true}>
            <View class="flex-1">
              <SidebarNav />
            </View>
            <SheetFooter class="p-3">
              <SheetClose class="w-full">关闭</SheetClose>
            </SheetFooter>
          </SheetContent>
        </Sheet>
      </If>

      <View class="min-w-0 flex-row items-baseline gap-2">
        <Text class="truncate text-base font-semibold text-foreground" role="header" accessibilityLevel={1}>{ROUTE_TITLES[route()]}</Text>
        <If when={!compact()}>
          <Text class="truncate text-xs text-muted-foreground">2026-12-28 · 周一 · 已收盘</Text>
        </If>
      </View>

      <WindowDragArea />

      <If when={!compact()}>
        <View class="w-72 flex-row items-center gap-1.5">
          <Input
            value={searchQuery()}
            onChange={({ value }) => searchQuery.set(value)}
            onSubmit={() => toast("全局搜索暂为静态预览", { kind: "info" })}
            placeholder="搜索股票、代码或命令"
            accessibilityLabel="全局搜索"
            size="sm"
            class="min-w-0 flex-1"
          />
          <Text class="shrink-0 rounded-(--radius-sm) border border-border px-1.5 py-0.5 font-mono text-xs text-muted-foreground">⌘ K</Text>
        </View>
      </If>

      <View class="flex-row items-center gap-1">
        <ToggleGroup
          variant="outline"
          size="sm"
          value={[appearance()]}
          onChange={({ value }) => {
            if (value[0]) setAppearance(value[0] as "system" | "light" | "dark");
          }}
          accessibilityLabel="外观"
        >
          <Each of={APPEARANCES} key={(item) => item.value}>
            {(item) => (
              <ToggleGroupItem value={item().value} accessibilityLabel={item().label}>
                <Icon icon={item().icon} size={14} />
              </ToggleGroupItem>
            )}
          </Each>
        </ToggleGroup>

        <Button
          variant="ghost"
          iconOnly
          accessibilityLabel="刷新数据"
          loading={props.refreshing}
          onPress={props.onRefresh}
        >
          <Icon icon={RefreshCw} size={16} />
        </Button>
        <Button
          variant="ghost"
          iconOnly
          accessibilityLabel="通知"
          tooltip={<Tooltip>通知</Tooltip>}
          onPress={() => navigate("alerts")}
        >
          <Icon icon={BellRing} size={16} />
        </Button>
        <Button
          variant="ghost"
          iconOnly
          accessibilityLabel="更多操作"
          tooltip={<Tooltip>更多操作</Tooltip>}
          onPress={() => toast("这是静态预览中的更多操作", { kind: "info" })}
        >
          <Icon icon={Ellipsis} size={16} />
        </Button>
      </View>
    </View>
  );
}

function StatusBar() {
  const compact = () => windowSize().width < 1050;
  return (
    <View class="h-7 shrink-0 flex-row items-center gap-3 border-t border-border bg-muted px-3 text-xs text-muted-foreground">
      <View class="flex-row items-center gap-1.5">
        <Icon icon={Wifi} size={12} class="text-success" />
        <Text class="text-xs text-current">连接正常</Text>
      </View>
      <If when={!compact()}>
        <View class="h-3 w-px bg-border" />
        <View class="flex-row items-center gap-1.5">
          <Icon icon={Database} size={12} class="text-current" />
          <Text class="text-xs text-current">数据更新 15:32</Text>
        </View>
      </If>
      <View class="h-3 w-px bg-border" />
      <View class="flex-row items-center gap-1.5">
        <Icon icon={ShieldCheck} size={12} class="text-success" />
        <Text class="text-xs text-current">数据源 3/4 正常</Text>
      </View>
      <View class="flex-1" />
      <If when={!compact()}>
        <Text class="text-xs text-current">后台任务 2</Text>
        <View class="h-3 w-px bg-border" />
      </If>
      <Text class="text-xs text-current">Rust Core {NATIVE_SUMMARY.apiVersion} · {NATIVE_SUMMARY.stage}</Text>
    </View>
  );
}

const PRODUCT_TITLE = "股票智能分析";

/** The document/window title for page `id`: the product name on the home page. */
export function titleOf(id: RouteId): string {
  return id === "home" ? PRODUCT_TITLE : `${ROUTE_TITLES[id]} · ${PRODUCT_TITLE}`;
}

export function Shell(props: { onRefresh: () => void; refreshing: boolean; children?: JSX.Element }) {
  const showSidebar = () => windowSize().width >= 1050;
  return (
    <View class="flex-1 bg-background pt-[env(safe-area-inset-top)] pr-[env(safe-area-inset-right)] pb-[env(safe-area-inset-bottom)] pl-[env(safe-area-inset-left)]">
      <Head title={titleOf(route())} />
      <TopBar onRefresh={props.onRefresh} refreshing={props.refreshing} />
      <View class="flex-1 min-h-0 flex-row">
        <If when={showSidebar()}>
          <View class="w-56 shrink-0 border-r border-sidebar-border bg-sidebar">
            <SidebarNav />
          </View>
        </If>
        {props.children}
      </View>
      <StatusBar />
    </View>
  );
}

export function RightContextPanel() {
  return (
    <View class="hidden w-80 shrink-0 flex-col border-l border-border bg-card min-[1360px]:flex">
      <Scroll class="flex-1 min-h-0" contentClass="gap-5 p-4">
        <View class="gap-3">
          <View class="flex-row items-center justify-between gap-2">
            <Text class="text-sm font-semibold text-foreground" role="header" accessibilityLevel={2}>最近一次分析</Text>
            <Badge variant="success" presentation="dot">已完成</Badge>
          </View>
          <View class="gap-1">
            <View class="flex-row items-baseline justify-between gap-3">
              <View class="gap-0.5">
                <Text class="text-base font-semibold text-foreground">贵州茅台</Text>
                <Text class="font-mono text-xs text-muted-foreground">600519 · 沪市</Text>
              </View>
              <View class="items-end">
                <Text class="font-mono text-lg font-semibold tabular-nums text-foreground">82</Text>
                <Text class="text-xs text-muted-foreground">综合评分</Text>
              </View>
            </View>
          </View>
          <Progress value={82} accessibilityLabel="综合评分 82" trackClass="h-1.5" />
          <View class="flex-row flex-wrap gap-1.5">
            <Badge variant="info">基本面稳健</Badge>
            <Badge variant="warning">估值偏高</Badge>
            <Badge variant="secondary">建议观察</Badge>
          </View>
          <Text class="text-sm leading-5 text-muted-foreground">
            盈利质量维持高位，现金流与品牌壁垒仍强；短期估值已接近近三年高位，等待更佳赔率。
          </Text>
          <Button
            variant="outline"
            size="sm"
            onPress={() => navigate("agent")}
            class="w-full justify-between"
          >
            <Text class="text-sm text-current">查看完整报告</Text>
            <Icon icon={ChevronRight} size={14} class="text-current" />
          </Button>
        </View>

        <View class="h-px bg-border" />

        <View class="gap-2.5">
          <Text class="text-sm font-semibold text-foreground" role="header" accessibilityLevel={2}>数据源健康度</Text>
          <View class="gap-2">
            <View class="flex-row items-center gap-2">
              <Icon icon={CircleCheck} size={14} class="text-success" />
              <Text class="flex-1 text-sm text-foreground">A 股行情</Text>
              <Text class="text-xs text-muted-foreground">15:00</Text>
            </View>
            <View class="flex-row items-center gap-2">
              <Icon icon={CircleCheck} size={14} class="text-success" />
              <Text class="flex-1 text-sm text-foreground">港股与美股</Text>
              <Text class="text-xs text-muted-foreground">16:08</Text>
            </View>
            <View class="flex-row items-center gap-2">
              <Icon icon={CircleCheck} size={14} class="text-success" />
              <Text class="flex-1 text-sm text-foreground">新闻与公告</Text>
              <Text class="text-xs text-muted-foreground">15:28</Text>
            </View>
            <View class="flex-row items-center gap-2">
              <Icon icon={CircleAlert} size={14} class="text-warning" />
              <Text class="flex-1 text-sm text-foreground">LLM 分析</Text>
              <Text class="text-xs text-warning">待配置</Text>
            </View>
          </View>
        </View>

        <View class="h-px bg-border" />

        <View class="gap-2">
          <Text class="text-sm font-semibold text-foreground" role="header" accessibilityLevel={2}>快捷操作</Text>
          <Button variant="ghost" size="sm" onPress={() => navigate("screener")} class="w-full justify-start px-2">
            <Icon icon={ListFilter} size={14} class="text-current" />
            <View class="min-w-0 flex-1">
              <Text class="truncate text-sm text-current">运行自选扫描</Text>
            </View>
            <Badge variant="secondary">2 条规则</Badge>
          </Button>
          <Button variant="ghost" size="sm" onPress={() => navigate("alerts")} class="w-full justify-start px-2">
            <Icon icon={Plus} size={14} class="text-current" />
            <Text class="flex-1 text-left text-sm text-current">创建价格提醒</Text>
          </Button>
          <Button variant="ghost" size="sm" onPress={() => toast("插件中心已纳入下一阶段", { kind: "info" })} class="w-full justify-start px-2">
            <Icon icon={Bot} size={14} class="text-current" />
            <Text class="flex-1 text-left text-sm text-current">打开插件中心</Text>
          </Button>
        </View>

        <View class="rounded-(--radius-md) border border-accent bg-accent/45 p-3">
          <View class="gap-1.5">
            <View class="flex-row items-center gap-2">
              <Icon icon={Sparkles} size={15} class="text-primary" />
              <Text class="text-sm font-medium text-foreground">问一下策略助手</Text>
            </View>
            <Text class="text-xs leading-4 text-muted-foreground">
              结合当前自选与最新报告中回答，支持行情、估值和风险追问。
            </Text>
            <Button variant="outline" size="sm" onPress={() => navigate("agent")} class="mt-1 self-start">
              <Icon icon={Bot} size={14} class="text-current" />
              <Text class="text-sm text-current">打开策略问股</Text>
            </Button>
          </View>
        </View>
      </Scroll>
    </View>
  );
}

export function PlaceholderPage(props: { route: RouteId }) {
  const iconMap: Record<string, string> = {
    agent: Sparkles,
    screener: ListFilter,
    holdings: Briefcase,
    signals: Activity,
    backtest: History,
    alerts: BellRing,
    data: Database,
    usage: Gauge,
    settings: Settings,
    gallery: Sparkles,
  };
  return (
    <Scroll class="flex-1 min-h-0" contentClass="gap-5 p-4 md:p-6">
      <View class="gap-1">
        <Text class="text-xl font-semibold text-foreground" role="header" accessibilityLevel={1}>{ROUTE_TITLES[props.route]}</Text>
        <Text class="text-sm text-muted-foreground">模块入口已预留，下一步将接入插件与业务数据。</Text>
      </View>
      <View class="items-center justify-center gap-4 rounded-(--radius-lg) border border-dashed border-border bg-card px-6 py-16">
        <View class="size-11 items-center justify-center rounded-full bg-muted">
          <Icon icon={iconMap[props.route] ?? Sparkles} size={20} class="text-muted-foreground" />
        </View>
        <View class="max-w-96 items-center gap-1">
          <Text class="text-base font-semibold text-foreground">{ROUTE_TITLES[props.route]}</Text>
          <Text class="text-center text-sm leading-5 text-muted-foreground">
            这里将成为该模块的主工作区。当前版本主要用于验收应用外壳、信息层级和设计系统。
          </Text>
        </View>
        <Button variant="outline" size="sm" onPress={() => navigate("home")}>返回今日概览</Button>
      </View>
    </Scroll>
  );
}
