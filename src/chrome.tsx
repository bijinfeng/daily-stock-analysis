import { Image, Scroll, Text, View, effect, resource, signal, windowSize, type JSX } from "nsh";
import { titleBar } from "nsh/desktop";
import { Head } from "nsh/web";
import { Icon } from "nsh-icon";
import {
  Activity,
  BellRing,
  Bot,
  Briefcase,
  ChevronLeft,
  ChevronRight,
  CircleAlert,
  CircleCheck,
  Database,
  Download,
  Ellipsis,
  Gauge,
  History,
  LayoutDashboard,
  ListFilter,
  LogOut,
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
  X,
} from "nsh-icon-lucide";
import {
  AlertDialog,
  AlertDialogAction,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
  Badge,
  ToggleGroup,
  Tooltip,
  toast,
} from "nsh-ui";
import { Button, ToggleGroupItem, Input } from "./components/ui";
import brandIcon from "../assets/icon.svg";
import { ROUTE_TITLES, NAV_SECTIONS, type NavIcon, type RouteId } from "./routes";
import { mobileNavOpen, navigate, route, setMobileNavOpen, unknownRoute } from "./router";
import { appearance, setAppearance } from "./store";
import { fetchAlertRules, fetchHealth, fetchPlugins, isNetworkFailure, type Health, type PluginStatus } from "./api";
import { fmtClock, pluginStateLabel } from "./format";
import { openSettingsSection } from "./pages/settings-page";
import { discoveredUpdate } from "./updater";
import { Contract } from "dsa-native";
import { titleBarPadding } from "./titlebar";
import { getServerOverride, serverAddressLabel, serverConfigRevision } from "./server-config";
import {
  embeddedServerError,
  embeddedServerStatus,
  embeddedServerSupported,
  embeddedServerUrl,
  retryEmbeddedServer,
} from "./embedded-server";

const healthKeySuffix = () =>
  `${serverConfigRevision()}-${embeddedServerStatus()}-${embeddedServerUrl()}`;

function embeddedServerPrimary(): boolean {
  return embeddedServerSupported() && getServerOverride() === null;
}

function embeddedServerStarting(): boolean {
  return embeddedServerPrimary() && embeddedServerStatus() === "starting";
}

function embeddedServerFailed(): boolean {
  return embeddedServerPrimary() && embeddedServerStatus() === "failed";
}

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
        <Text class="truncate text-xs text-muted-foreground">个人投资工作台</Text>
      </View>
    </View>
  );
}

function navLabel(id: string, fallback: string) {
  return NAV_LABELS[id] ?? fallback;
}

function todayLabel(): string {
  const now = new Date();
  const weekdays = ["周日", "周一", "周二", "周三", "周四", "周五", "周六"];
  const pad = (value: number) => String(value).padStart(2, "0");
  return `${now.getFullYear()}-${pad(now.getMonth() + 1)}-${pad(now.getDate())} · ${weekdays[now.getDay()]}`;
}

function clockOf(timestamp: string | null | undefined): string {
  if (!timestamp) return "—";
  const result = fmtClock(timestamp);
  return result === "—" ? timestamp : result;
}

function formatUptimeSeconds(value: number | undefined): string {
  if (value === undefined || !Number.isFinite(value) || value < 0) return "—";
  const total = Math.floor(value);
  const hours = Math.floor(total / 3600);
  const minutes = Math.floor((total % 3600) / 60);
  return hours > 0 ? `${hours} 时 ${minutes} 分` : `${minutes} 分 ${total % 60} 秒`;
}

function isMarketPlugin(plugin: PluginStatus): boolean {
  return (
    plugin.id.startsWith("market") ||
    (plugin.providers ?? []).some((provider) => provider.startsWith("market"))
  );
}

const SEARCH_ROUTES: { keys: string[]; route: RouteId; section?: string }[] = [
  { keys: ["今日概览", "概览", "首页", "home", "overview"], route: "home" },
  { keys: ["策略问股", "问股", "agent", "策略", "chat"], route: "agent" },
  { keys: ["智能选股", "选股", "screener", "screen"], route: "screener" },
  { keys: ["真实持仓", "持仓", "组合", "portfolio", "holdings"], route: "holdings" },
  { keys: ["决策信号", "信号", "signals", "signal"], route: "signals" },
  { keys: ["历史回测", "回测", "backtest"], route: "backtest" },
  { keys: ["提醒", "alerts", "alert"], route: "alerts" },
  { keys: ["数据中心", "数据", "行情", "data", "quote"], route: "data" },
  { keys: ["token 用量", "用量", "usage", "token"], route: "usage" },
  { keys: ["系统设置", "设置", "settings"], route: "settings" },
  { keys: ["插件中心", "插件"], route: "settings", section: "plugins" },
  { keys: ["系统配置", "配置"], route: "settings", section: "system-config" },
  { keys: ["系统运维", "运维", "诊断"], route: "settings", section: "system-ops" },
  { keys: ["外观", "主题", "appearance"], route: "settings", section: "appearance" },
  { keys: ["服务器连接", "服务器", "server"], route: "settings", section: "server" },
  { keys: ["通知渠道", "通知", "notifications"], route: "settings", section: "notifications" },
  { keys: ["llm 与数据源", "llm", "数据源", "模型服务"], route: "settings", section: "integrations" },
  { keys: ["旧数据导入", "旧数据", "导入", "legacy"], route: "settings", section: "legacy-import" },
  { keys: ["关于", "版本", "about"], route: "settings", section: "about" },
  { keys: ["组件画廊", "画廊", "gallery"], route: "gallery" },
  { keys: ["登录", "login"], route: "login" },
];

function runGlobalSearch(raw: string) {
  const needle = raw.trim().toLowerCase();
  if (!needle) return;
  const match = SEARCH_ROUTES.find((entry) =>
    entry.keys.some((key) => {
      const lower = key.toLowerCase();
      return lower === needle || lower.startsWith(needle);
    }),
  );
  if (match) {
    if (match.route === "settings") {
      const section = match.section ?? (needle.includes("插件") ? "plugins" : undefined);
      if (section) openSettingsSection(section as Parameters<typeof openSettingsSection>[0]);
    }
    navigate(match.route);
    searchQuery.set("");
    return;
  }
  toast("没有找到相关页面，试试：今日概览、提醒、系统设置", { kind: "info" });
}

function SidebarNav(props: { authEnabled?: boolean; onLogout?: () => void }) {
  const active = () => route();
  const confirmLogout = signal(false);
  const alerts = resource(() => "sidebar-alerts", async (_key, { signal: abort }) => {
    try {
      return await fetchAlertRules({ page_size: 100 }, abort);
    } catch {
      return null;
    }
  });
  const enabledAlerts = () => (alerts()?.items ?? []).filter((rule) => rule.enabled).length;
  return (
    <View class="flex-1 gap-4 overflow-hidden">
      <View class="gap-2 px-3 pt-4">
        <Brand />
      </View>

      <Scroll class="flex-1 min-h-0" contentClass="gap-5 px-2 pb-3">
        <Each of={NAV_SECTIONS} key={(section) => section.id}>
          {(section) => (
            <View class="gap-1">
              <Text class="px-2 pb-1 text-xs font-medium text-muted-foreground">{section().titleKey === "nav.section.research" ? "研究" : section().titleKey === "nav.section.portfolio" ? "组合" : "系统"}</Text>
              <Each of={section().items} key={(item) => item.id}>
                {(item) => {
                  const current = () => !unknownRoute() && item().id === active();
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
                      <If when={item().id === "alerts" && enabledAlerts() > 0}>
                        <Badge variant="warning" class="px-1.5 py-0 text-xs tabular-nums">
                          {enabledAlerts()}
                        </Badge>
                      </If>
                    </Button>
                  );
                }}
              </Each>
            </View>
          )}
        </Each>
      </Scroll>

      <If when={props.authEnabled && props.onLogout}>
        <View class="gap-2 border-t border-sidebar-border p-3">
          <Button
            variant="ghost"
            size="sm"
            onPress={() => confirmLogout.set(true)}
            class="w-full justify-start text-sidebar-foreground"
            accessibilityLabel="退出登录"
          >
            <Icon icon={LogOut} size={16} class="text-current" />
            <Text class="flex-1 text-left text-sm text-current">退出登录</Text>
          </Button>
        </View>
      </If>
      <AlertDialog
        open={confirmLogout()}
        onOpenChange={({ open, reason }) => {
          if (!open && reason !== "select") confirmLogout.set(false);
        }}
      >
        <AlertDialogContent size="sm">
          <AlertDialogHeader>
            <AlertDialogTitle>退出登录？</AlertDialogTitle>
            <AlertDialogDescription>退出后需重新输入管理员密码才能进入工作台。</AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel accessibilityLabel="取消退出登录">取消</AlertDialogCancel>
            <AlertDialogAction
              accessibilityLabel="确认退出登录"
              onPress={() => {
                confirmLogout.set(false);
                props.onLogout?.();
              }}
            >
              <Text class="text-sm text-current">退出登录</Text>
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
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

function TopBar(props: { onRefresh: () => void; refreshing: boolean; authEnabled?: boolean; onLogout?: () => void }) {
  const compact = () => windowSize().width < 1050;
  effect(() => {
    if (!mobileNavOpen()) return;
    const scope = globalThis as {
      document?: any;
      setTimeout?: (handler: () => void, timeout?: number) => any;
      clearTimeout?: (id: any) => void;
      addEventListener?: (type: string, listener: (event: any) => void, capture?: boolean) => void;
      removeEventListener?: (type: string, listener: (event: any) => void, capture?: boolean) => void;
    };
    const doc = scope.document;
    const opener = doc?.activeElement ?? null;
    const findDialog = (): any => doc?.querySelector?.('[role="dialog"][aria-label="主导航"]') ?? null;
    const focusables = (dialog: any): any[] => {
      if (!dialog?.querySelectorAll) return [];
      return Array.from(dialog.querySelectorAll(
        'button:not([disabled]), [href], input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])',
      ) as ArrayLike<any>).filter((el: any) => el.getClientRects?.().length > 0 || el.offsetParent !== null);
    };
    let inerted: any[] = [];
    const setup = () => {
      const dialog = findDialog();
      if (!dialog) return;
      dialog.setAttribute("aria-modal", "true");
      const nextInerted: any[] = [];
      let node = dialog;
      while (node && node !== doc?.body) {
        const parent = node.parentElement;
        if (!parent) break;
        for (const sibling of Array.from(parent.children) as any[]) {
          const tag = String(sibling.tagName ?? "").toUpperCase();
          if (sibling === node || tag === "SCRIPT" || tag === "STYLE") continue;
          if (!sibling.hasAttribute("inert")) {
            sibling.setAttribute("inert", "");
            sibling.setAttribute("aria-hidden", "true");
            nextInerted.push(sibling);
          }
        }
        node = parent;
      }
      inerted = nextInerted;
      const list = focusables(dialog);
      (list[0] ?? dialog).focus?.();
    };
    const onKeyDown = (event: any) => {
      if (event.key === "Escape" || event.key === "escape") {
        event.preventDefault?.();
        setMobileNavOpen(false);
        return;
      }
      if (event.key !== "Tab") return;
      const dialog = findDialog();
      if (!dialog) return;
      const list = focusables(dialog);
      if (list.length === 0) {
        event.preventDefault?.();
        return;
      }
      const first = list[0];
      const last = list[list.length - 1];
      const active = doc?.activeElement;
      const inside = dialog.contains?.(active) ?? false;
      if (event.shiftKey) {
        if (!inside || active === first) {
          event.preventDefault?.();
          last.focus?.();
        }
      } else if (!inside || active === last) {
        event.preventDefault?.();
        first.focus?.();
      }
    };
    setup();
    const timer = scope.setTimeout?.(() => {
      if (!findDialog()) return;
      const dialog = findDialog();
      if (dialog && !dialog.contains?.(doc?.activeElement)) {
        const list = focusables(dialog);
        (list[0] ?? dialog).focus?.();
      }
    }, 0);
    scope.addEventListener?.("keydown", onKeyDown, true);
    return () => {
      if (timer !== undefined) scope.clearTimeout?.(timer);
      scope.removeEventListener?.("keydown", onKeyDown, true);
      for (const el of inerted) {
        el.removeAttribute("inert");
        el.removeAttribute("aria-hidden");
      }
      inerted = [];
      findDialog()?.removeAttribute("aria-modal");
      if (opener && typeof opener.focus === "function") opener.focus();
    };
  });
  const alerts = resource(() => "topbar-alerts", async (_key, { signal: abort }) => {
    try {
      return await fetchAlertRules({ page_size: 100 }, abort);
    } catch {
      return null;
    }
  });
  const enabledAlerts = () => (alerts()?.items ?? []).filter((rule) => rule.enabled).length;
  return (
    <View
      class="h-12 shrink-0 flex-row items-center gap-3 border-b border-border bg-background px-3 md:px-4"
      style={titleBarPadding(titleBar())}
    >
      <If when={compact()}>
        <Button variant="ghost" iconOnly accessibilityLabel="打开导航" onPress={() => setMobileNavOpen(true)}>
          <Icon icon={Menu} size={16} />
        </Button>
        {/* A plain overlay drawer, not a modal Sheet: NSH's modal layers push
            history entries of their own and unwind them with history.go on
            close, which races with the router's pushState on navigation. */}
        <If when={mobileNavOpen()}>
          <View
            class="fixed inset-0 z-50"
            captureKeys={["escape"]}
            onKeyDown={(e) => {
              if (e.key === "Escape" || e.key === "escape") setMobileNavOpen(false);
            }}
          >
            <View class="absolute inset-0 bg-black/50" onPress={() => setMobileNavOpen(false)} />
            <View
              class="absolute inset-y-0 left-0 w-72 flex-col border-r border-sidebar-border bg-sidebar text-sidebar-foreground shadow-lg"
              role="dialog"
              accessibilityLabel="主导航"
            >
              <View class="flex-row items-center justify-between border-b border-sidebar-border px-3 py-2">
                <Text class="text-sm font-semibold text-sidebar-foreground">导航</Text>
                <Button variant="ghost" size="sm" iconOnly accessibilityLabel="关闭导航" onPress={() => setMobileNavOpen(false)}>
                  <Icon icon={X} size={16} />
                </Button>
              </View>
              <View class="min-h-0 flex-1">
                <SidebarNav authEnabled={props.authEnabled} onLogout={props.onLogout} />
              </View>
            </View>
          </View>
        </If>
      </If>

      <View class="min-w-0 flex-row items-baseline gap-2">
        <Text class="truncate text-base font-semibold text-foreground">
          {unknownRoute() ? "页面未找到" : ROUTE_TITLES[route()]}
        </Text>
        <If when={!compact()}>
          <Text class="truncate text-xs text-muted-foreground">{todayLabel()}</Text>
        </If>
      </View>

      <WindowDragArea />

      <If when={!compact()}>
        <View class="w-72 flex-row items-center gap-1.5">
          <Input
            value={searchQuery()}
            onChange={({ value }) => searchQuery.set(value)}
            onSubmit={() => runGlobalSearch(searchQuery())}
            placeholder="搜索页面，回车跳转（如：提醒）"
            accessibilityLabel="全局搜索"
            size="sm"
            class="min-w-0 flex-1"
          />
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
              <ToggleGroupItem
                value={item().value}
                accessibilityLabel={item().label}
                tooltip={<Tooltip>{item().label}</Tooltip>}
              >
                <Icon icon={item().icon} size={14} />
              </ToggleGroupItem>
            )}
          </Each>
        </ToggleGroup>

        <If when={discoveredUpdate()}>
          <Button
            variant="ghost"
            size="sm"
            accessibilityLabel={`发现新版本 v${discoveredUpdate()?.version ?? ""}`}
            tooltip={<Tooltip>{`发现新版本 v${discoveredUpdate()?.version ?? ""}，查看更新`}</Tooltip>}
            onPress={() => {
              openSettingsSection("about");
              navigate("settings");
            }}
          >
            <Icon icon={Download} size={14} class="text-primary" />
            <Text class="text-xs text-primary">v{discoveredUpdate()?.version}</Text>
          </Button>
        </If>
        <Button
          variant="ghost"
          iconOnly
          accessibilityLabel="刷新数据"
          loading={props.refreshing}
          onPress={props.onRefresh}
        >
          <Icon icon={RefreshCw} size={16} />
        </Button>
        <View class="relative">
          <Button
            variant="ghost"
            iconOnly
            accessibilityLabel={enabledAlerts() > 0 ? `通知（${enabledAlerts()} 条启用提醒）` : "通知"}
            tooltip={<Tooltip>通知</Tooltip>}
            onPress={() => navigate("alerts")}
          >
            <Icon icon={BellRing} size={16} />
          </Button>
          <If when={enabledAlerts() > 0}>
            <Badge variant="warning" class="pointer-events-none absolute -top-1 -right-1 px-1 py-0 text-[10px] tabular-nums">
              {enabledAlerts()}
            </Badge>
          </If>
        </View>
      </View>
    </View>
  );
}

function StatusBar() {
  const compact = () => windowSize().width < 1050;
  const health = resource(() => `status-health-${healthKeySuffix()}`, async (_key, { signal: abort }) => {
    return await fetchHealth(abort);
  });
  const plugins = resource(() => "status-plugins", async (_key, { signal: abort }) => {
    try {
      return await fetchPlugins(abort);
    } catch {
      return null;
    }
  });
  const connected = () => health()?.status === "ok";
  const statusLabel = () => {
    if (embeddedServerStarting()) return "内嵌服务端启动中…";
    if (embeddedServerFailed()) return `内嵌服务端启动失败：${embeddedServerError()}`;
    if (health.error()) return "未连接";
    if (connected()) return "连接正常";
    if (health()) return `服务状态 ${health()!.status}`;
    return "连接中…";
  };
  const marketPlugins = () => (plugins()?.statuses ?? []).filter(isMarketPlugin);
  const healthySources = () =>
    marketPlugins().filter((plugin) => plugin.state === "running" || plugin.state === "initialized").length;
  return (
    <View class="h-7 shrink-0 flex-row items-center gap-3 border-t border-border bg-muted px-3 text-xs text-muted-foreground">
      <View class="flex-row items-center gap-1.5">
        <Icon
          icon={Wifi}
          size={12}
          class={
            embeddedServerFailed() || (health.error() && !embeddedServerStarting())
              ? "text-destructive"
              : connected()
                ? "text-success"
                : "text-muted-foreground"
          }
        />
        <Text class="text-xs text-current">{statusLabel()}</Text>
      </View>
      <If when={!compact() && health()}>
        <View class="h-3 w-px bg-border" />
        <View class="flex-row items-center gap-1.5">
          <Icon icon={Database} size={12} class="text-current" />
          <Text class="text-xs text-current">服务端时间 {clockOf(health()?.timestamp)}</Text>
        </View>
      </If>
      <View class="h-3 w-px bg-border" />
      <View class="flex-row items-center gap-1.5">
        <Icon icon={ShieldCheck} size={12} class={plugins() ? "text-success" : "text-muted-foreground"} />
        <Text class="text-xs text-current">
          {plugins()
            ? `行情插件 ${healthySources()}/${marketPlugins().length} 正常`
            : plugins.error()
              ? "行情插件不可用"
              : "行情插件检查中"}
        </Text>
      </View>
      <View class="flex-1" />
      <Text class="text-xs text-current">
        {health.error() || embeddedServerStarting() || embeddedServerFailed()
          ? "服务版本 未连接"
          : `服务版本 ${NATIVE_SUMMARY.apiVersion}`}
      </Text>
    </View>
  );
}

const PRODUCT_TITLE = "股票智能分析";

/** The document/window title for page `id`: the product name on the home page. */
export function titleOf(id: RouteId): string {
  if (unknownRoute()) return `页面未找到 · ${PRODUCT_TITLE}`;
  return id === "home" ? PRODUCT_TITLE : `${ROUTE_TITLES[id]} · ${PRODUCT_TITLE}`;
}

function ConnectionBanner() {
  const health = resource(() => `shell-health-${healthKeySuffix()}`, async (_key, { signal: abort }) => {
    return await fetchHealth(abort);
  });
  const offline = () => Boolean(health.error()) && isNetworkFailure(health.error());
  const openServerSettings = () => {
    openSettingsSection("server");
    navigate("settings");
  };
  const retry = () => {
    void retryEmbeddedServer().catch(() => {});
  };
  return (
    <>
      <If when={embeddedServerFailed()}>
        <View
          class="flex-row flex-wrap items-center gap-2 border-b border-destructive/30 bg-destructive/10 px-4 py-2"
          role="alert"
        >
          <Icon icon={CircleAlert} size={14} class="text-destructive" />
          <Text class="flex-1 text-sm text-foreground">
            {`内嵌服务端启动失败：${embeddedServerError()}`}
          </Text>
          <Button
            variant="outline"
            size="sm"
            onPress={retry}
            accessibilityLabel="重试内嵌服务端"
          >
            <Icon icon={RefreshCw} size={14} class="text-current" />
            <Text class="text-sm text-current">重试</Text>
          </Button>
          <Button
            variant="outline"
            size="sm"
            onPress={openServerSettings}
            accessibilityLabel="配置服务器地址"
          >
            <Icon icon={Settings} size={14} class="text-current" />
            <Text class="text-sm text-current">配置服务器地址</Text>
          </Button>
        </View>
      </If>
      <If when={embeddedServerStarting() && !embeddedServerFailed()}>
        <View class="flex-row flex-wrap items-center gap-2 border-b border-border bg-muted px-4 py-2">
          <Icon icon={RefreshCw} size={14} class="text-muted-foreground" />
          <Text class="flex-1 text-sm text-foreground">内嵌服务端启动中…</Text>
          <Button
            variant="outline"
            size="sm"
            onPress={openServerSettings}
            accessibilityLabel="配置服务器地址"
          >
            <Icon icon={Settings} size={14} class="text-current" />
            <Text class="text-sm text-current">配置服务器地址</Text>
          </Button>
        </View>
      </If>
      <If when={!embeddedServerFailed() && !embeddedServerStarting() && offline()}>
        <View
          class="flex-row flex-wrap items-center gap-2 border-b border-destructive/30 bg-destructive/10 px-4 py-2"
          role="alert"
        >
          <Icon icon={CircleAlert} size={14} class="text-destructive" />
          <Text class="flex-1 text-sm text-foreground">
            无法连接到服务端 {serverAddressLabel()}
          </Text>
          <Button
            variant="outline"
            size="sm"
            onPress={openServerSettings}
            accessibilityLabel="配置服务器地址"
          >
            <Icon icon={Settings} size={14} class="text-current" />
            <Text class="text-sm text-current">配置服务器地址</Text>
          </Button>
        </View>
      </If>
    </>
  );
}

export function Shell(props: { onRefresh: () => void; refreshing: boolean; authEnabled?: boolean; onLogout?: () => void; children?: JSX.Element }) {
  const showSidebar = () => windowSize().width >= 1050;
  return (
    <View class="flex-1 bg-background pt-[env(safe-area-inset-top)] pr-[env(safe-area-inset-right)] pb-[env(safe-area-inset-bottom)] pl-[env(safe-area-inset-left)]">
      <Head title={titleOf(route())} />
      <TopBar onRefresh={props.onRefresh} refreshing={props.refreshing} authEnabled={props.authEnabled} onLogout={props.onLogout} />
      <ConnectionBanner />
      <View class="flex-1 min-h-0 flex-row">
        <If when={showSidebar()}>
          <View class="w-56 shrink-0 border-r border-sidebar-border bg-sidebar">
            <SidebarNav authEnabled={props.authEnabled} onLogout={props.onLogout} />
          </View>
        </If>
        {props.children}
      </View>
      <StatusBar />
    </View>
  );
}

export function RightContextPanel() {
  const health = resource(() => `right-health-${healthKeySuffix()}`, async (_key, { signal: abort }) => {
    try {
      return await fetchHealth(abort);
    } catch {
      return null;
    }
  });
  const plugins = resource(() => "right-plugins", async (_key, { signal: abort }) => {
    try {
      return await fetchPlugins(abort);
    } catch {
      return null;
    }
  });
  const marketPlugins = () => (plugins()?.statuses ?? []).filter(isMarketPlugin);
  const dataSourcesOpen = signal(false);
  const panelOpen = signal(true);
  const healthySources = () => marketPlugins().filter((plugin) => plugin.state === "running" || plugin.state === "initialized").length;
  return (
    <>
      <If when={!panelOpen()}>
        <View class="hidden w-10 shrink-0 flex-col items-center border-l border-border bg-card pt-3 min-[1280px]:flex">
          <Button variant="ghost" size="xs" iconOnly expanded={false} onPress={() => panelOpen.set(true)} accessibilityLabel="展开右侧面板">
            <Icon icon={ChevronLeft} size={14} class="text-muted-foreground" />
          </Button>
        </View>
      </If>
      <If when={panelOpen()}>
        <View class="hidden w-80 shrink-0 flex-col border-l border-border bg-card min-[1280px]:flex">
      <View class="flex-row items-center justify-between gap-2 border-b border-border px-3 py-1">
        <Text class="text-xs font-medium text-muted-foreground">上下文</Text>
        <Button variant="ghost" size="xs" expanded={true} onPress={() => panelOpen.set(false)} accessibilityLabel="收起右侧面板">
          <Icon icon={ChevronRight} size={14} class="text-muted-foreground" />
          <Text class="text-xs text-current">收起</Text>
        </Button>
      </View>
      <Scroll class="flex-1 min-h-0" contentClass="gap-4 p-4">
        <View class="gap-2.5">
          <View class="flex-row items-center justify-between gap-2">
            <Text class="text-sm font-semibold text-foreground" role="header" accessibilityLevel={2}>
              数据源健康度
            </Text>
            <Badge variant={marketPlugins().length > 0 && healthySources() === marketPlugins().length ? "success" : "warning"}>
              {healthySources()}/{marketPlugins().length} 正常
            </Badge>
          </View>
          <Button
            variant="ghost"
            size="xs"
            onPress={() => dataSourcesOpen.set(!dataSourcesOpen())}
            accessibilityLabel={dataSourcesOpen() ? "收起数据源明细" : "展开数据源明细"}
            class="self-start"
          >
            <Text class="text-xs text-current">{dataSourcesOpen() ? "收起明细" : "展开明细"}</Text>
          </Button>
          <If when={marketPlugins().length === 0}>
            <Text class="text-xs text-muted-foreground">
              {plugins.error() ? "无法加载数据源插件状态" : "暂无数据源插件"}
            </Text>
          </If>
          <If when={dataSourcesOpen()}>
            <Each of={marketPlugins()} key={(plugin) => plugin.id}>
              {(plugin) => (
                <View class="flex-row items-center gap-2">
                  <Icon
                    icon={plugin().state === "running" || plugin().state === "initialized" ? CircleCheck : CircleAlert}
                    size={14}
                    class={plugin().state === "running" || plugin().state === "initialized" ? "text-success" : "text-warning"}
                  />
                  <Text class="flex-1 truncate text-sm text-foreground">{plugin().name || plugin().id}</Text>
                  <Text class="text-xs text-muted-foreground">{pluginStateLabel(plugin().state)}</Text>
                </View>
              )}
            </Each>
          </If>
        </View>

        <View class="h-px bg-border" />

        <View class="gap-2">
          <Text class="text-sm font-semibold text-foreground" role="header" accessibilityLevel={2}>
            快捷操作
          </Text>
          <Button variant="ghost" size="sm" onPress={() => navigate("screener")} class="w-full justify-start px-2">
            <Icon icon={ListFilter} size={14} class="text-current" />
            <View class="min-w-0 flex-1">
              <Text class="truncate text-sm text-current">运行自选扫描</Text>
            </View>
          </Button>
          <Button variant="ghost" size="sm" onPress={() => navigate("alerts")} class="w-full justify-start px-2">
            <Icon icon={Plus} size={14} class="text-current" />
            <Text class="flex-1 text-left text-sm text-current">创建价格提醒</Text>
          </Button>
          <Button
            variant="ghost"
            size="sm"
            onPress={() => {
              openSettingsSection("plugins");
              navigate("settings");
            }}
            class="w-full justify-start px-2"
          >
            <Icon icon={Bot} size={14} class="text-current" />
            <Text class="flex-1 text-left text-sm text-current">打开插件中心</Text>
          </Button>
        </View>

        <View class="rounded-(--radius-md) border border-accent bg-accent/45 p-3">
          <View class="gap-1.5">
            <View class="flex-row items-center gap-2">
              <Icon icon={Sparkles} size={15} class="text-primary" />
              <Text class="text-sm font-medium text-foreground">问一下策略问股</Text>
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
      </If>
    </>
  );
}

export function NotFoundPage() {
  return (
    <Scroll class="flex-1 min-h-0" contentClass="gap-4 p-4 md:p-6">
      <View class="items-center justify-center gap-3 rounded-(--radius-lg) border border-border bg-card px-6 py-10">
        <Text class="font-mono text-2xl font-semibold text-muted-foreground">404</Text>
        <Text class="text-base font-semibold text-foreground" role="header" accessibilityLevel={1}>
          页面未找到
        </Text>
        <Text class="max-w-96 text-center text-sm leading-5 text-muted-foreground">
          你访问的页面不存在或已被移除。可以返回上一页，或从常用入口继续。
        </Text>
        <View class="flex-row flex-wrap items-center justify-center gap-2">
          <Button onPress={() => navigate("home")}>返回今日概览</Button>
          <Button variant="ghost" onPress={() => navigate("agent")}>策略问股</Button>
          <Button variant="ghost" onPress={() => navigate("data")}>数据中心</Button>
        </View>
      </View>
    </Scroll>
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
