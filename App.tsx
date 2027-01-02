import { Text, View, effect, mount, resource, signal } from "nsh";
import { Head } from "nsh/web";
import { Progress, Toaster, setTranslator, toast } from "nsh-ui";
import { NotFoundPage, Shell, PlaceholderPage } from "./src/chrome";
import { HomePage } from "./src/workspace";
import { DataPage } from "./src/data-page";
import { LoginPage } from "./src/pages/login-page";
import { SettingsPage, openSettingsSection } from "./src/pages/settings-page";
import { AlertsPage } from "./src/pages/alerts-page";
import { AgentPage, createAgentWorkspace, type AgentHandoff } from "./src/pages/agent-page";
import { BacktestPage } from "./src/pages/backtest-page";
import { GalleryPage } from "./src/pages/gallery-page";
import { HoldingsPage } from "./src/pages/holdings-page";
import { ScreenerPage } from "./src/pages/screener-page";
import { SignalsPage } from "./src/pages/signals-page";
import { UsagePage } from "./src/pages/usage-page";
import { initRouter, navigate, route, routeUrl, unknownRoute, redirectToLogin, returnFromLogin } from "./src/router";
import { restorePreferences } from "./src/store";
import { getServerOverride, resolveServerBase, restoreServerConfig, serverConfigRevision } from "./src/server-config";
import {
  embeddedServerReadyTick,
  embeddedServerStatus,
  embeddedServerSupported,
  startEmbeddedServer,
} from "./src/embedded-server";
import { fetchAuthStatus, errorMessage, logout } from "./src/api";
import { checkForUpdate as checkAppUpdate, setDiscoveredUpdate } from "./src/updater";

function App() {
  let startupUpdateChecked = false;
  const query = signal("");
  const agentWorkspace = createAgentWorkspace();
  const openAgent = (context?: AgentHandoff) => {
    // Set the handoff before navigation. Generic navigation never replays Home's query.
    if (context?.text.trim()) agentWorkspace.context.set(context);
    navigate("agent");
  };
  const dataRefreshTick = signal(0);
  const authTick = signal(0);
  const authOverride = signal<boolean | null>(null);
  const authInitialized = signal(false);
  const resetAgentIdentity = () => {
    agentWorkspace.reset();
    query.set("");
  };
  let backendIdentity = resolveServerBase().base;
  effect(() => {
    serverConfigRevision();
    const identity = resolveServerBase().base;
    if (identity === backendIdentity) return;
    backendIdentity = identity;
    resetAgentIdentity();
    authOverride.set(null);
    authTick.set(authTick() + 1);
  });

  const auth = resource(authTick, async (_tick, { signal: abort }) => {
    const epoch = agentWorkspace.epoch();
    try {
      const status = await fetchAuthStatus(abort);
      if (epoch !== agentWorkspace.epoch()) return null;
      if (status.authEnabled && !status.loggedIn) {
        resetAgentIdentity();
        // A successful login is optimistic only until the next authoritative
        // response, even when the backend address/identity did not change.
        authOverride.set(null);
      }
      return status;
    } catch {
      return null;
    } finally {
      if (epoch === agentWorkspace.epoch()) authInitialized.set(true);
    }
  });

  effect(() => {
    if (startupUpdateChecked) return;
    startupUpdateChecked = true;
    checkAppUpdate()
      .then((update) => {
        if (!update) return;
        setDiscoveredUpdate(update);
        toast(`发现新版本 v${update.version}`, {
          kind: "info",
          description: "前往 设置 → 关于 查看更新详情",
          action: { id: "view-update", label: "查看更新" },
        })
          .then((result) => {
            if (result.action === "view-update") {
              openSettingsSection("about");
              navigate("settings");
            }
          })
          .catch(() => {});
      })
      .catch(() => {});
  });

  let embeddedReadySeen = embeddedServerReadyTick();
  effect(() => {
    const tick = embeddedServerReadyTick();
    if (tick === embeddedReadySeen) return;
    embeddedReadySeen = tick;
    authTick.set(authTick() + 1);
    dataRefreshTick.set(dataRefreshTick() + 1);
  });

  // A backend recheck must not destroy the current settings subpage while it loads.
  const authPending = () => !authInitialized() && auth.loading() && auth() === undefined;
  const needsLogin = () =>
    authOverride() === false ||
    (authOverride() === null && auth()?.authEnabled === true && auth()?.loggedIn === false);

  // Also guard address moves after the initial auth request (back/forward or
  // typed links). The complete return lives in the login URL, surviving reload.
  effect(() => {
    routeUrl();
    if (needsLogin() && route() !== "login") redirectToLogin();
  });

  const enterFromLogin = () => {
    resetAgentIdentity();
    authOverride.set(true);
    returnFromLogin();
    authTick.set(authTick() + 1);
  };

  const afterLogout = () => {
    resetAgentIdentity();
    authOverride.set(false);
    navigate("login", { history: "replace" });
    authTick.set(authTick() + 1);
  };

  const logoutFromShell = async () => {
    const epoch = agentWorkspace.epoch();
    try {
      await logout();
    } catch (err) {
      if (epoch !== agentWorkspace.epoch()) return;
      toast("退出登录失败", { kind: "error", description: errorMessage(err) });
      return;
    }
    if (epoch === agentWorkspace.epoch()) afterLogout();
  };

  const refresh = () => {
    if (unknownRoute() || (route() !== "home" && route() !== "data")) {
      toast("当前页面不支持全局刷新", { kind: "info", description: "请使用页面内的刷新或重试操作。" });
      return;
    }
    dataRefreshTick.set(dataRefreshTick() + 1);
    // Resources refetch independently; their tick is not a completion signal.
    toast("已请求刷新", { kind: "info", description: "仅请求当前页面数据；加载结果和错误请查看页面。" });
  };

  const page = () => {
    if (authPending()) {
      return (
        <View class="flex-1 items-center justify-center p-6">
          <Text class="text-sm text-muted-foreground">正在检查登录状态…</Text>
        </View>
      );
    }
    if (route() === "login" || needsLogin()) {
      return <LoginPage onEnter={enterFromLogin} onLogout={afterLogout} />;
    }
    if (unknownRoute()) return <NotFoundPage />;
    switch (route()) {
      case "home":
        return (
          <HomePage
            query={query()}
            refreshTick={dataRefreshTick()}
            onQuery={(value) => query.set(value)}
            onPick={(value) => openAgent({ kind: "stock", text: value })}
            onOpenAgent={(question) => openAgent(question?.trim() ? { kind: "question", text: question } : undefined)}
            onRunScan={() => navigate("screener")}
            onOpenAlerts={() => navigate("alerts")}
            onOpenData={() => navigate("data")}
          />
        );
      case "data":
        return <DataPage refreshTick={dataRefreshTick()} />;
      case "alerts":
        return <AlertsPage />;
      case "agent":
        return <AgentPage workspace={agentWorkspace} />;
      case "signals":
        return <SignalsPage />;
      case "holdings":
        return <HoldingsPage />;
      case "backtest":
        return <BacktestPage />;
      case "gallery":
        return <GalleryPage />;
      case "screener":
        return <ScreenerPage />;
      case "usage":
        return <UsagePage />;
      case "settings":
        return <SettingsPage />;
      case "login":
        return <LoginPage onEnter={enterFromLogin} onLogout={afterLogout} />;
      default:
        return <PlaceholderPage route={route()} />;
    }
  };

  const authScreen = () => route() === "login" || needsLogin();

  return (
    <View class="flex-1">
    <If when={authScreen()}>
      <View class="flex-1 bg-background pt-[env(safe-area-inset-top)] pr-[env(safe-area-inset-right)] pb-[env(safe-area-inset-bottom)] pl-[env(safe-area-inset-left)]">
        <Head title="登录 · 股票智能分析" />
        {page()}
        <Toaster class="max-w-sm self-end" offset={{ top: 56, right: 16, bottom: null }} />
      </View>
    </If>
    <If when={!authScreen()}>
      <Shell onRefresh={refresh} refreshing={false} authEnabled={auth()?.authEnabled === true && auth()?.loggedIn === true} onLogout={logoutFromShell}>
        {page()}
        <Toaster class="max-w-sm self-end" offset={{ top: 56, right: 16, bottom: null }} />
      </Shell>
    </If>
    </View>
  );
}

const TRANSLATIONS: Record<string, string> = {
  clear: "清空",
  search: "搜索",
  "no-items": "没有匹配项",
  close: "关闭",
  loading: "加载中",
  cancel: "取消",
  back: "返回",
  confirm: "确认",
  "clear-selection": "清除选择",
};
setTranslator((key) => TRANSLATIONS[String(key)] ?? null);

function StartupScreen() {
  return (
    <View class="flex-1 items-center justify-center gap-4 bg-background p-6">
      <Head title="启动中 · 股票智能分析" />
      <View class="w-full max-w-sm items-center gap-3 rounded-(--radius-lg) border border-border bg-card p-6">
        <Progress indeterminate trackClass="w-40" accessibilityLabel="内嵌服务端启动中" />
        <Text class="text-base font-medium text-foreground">内嵌服务端启动中…</Text>
        <Text class="text-center text-sm text-muted-foreground">
          正在准备本机服务端，首次启动可能需要几秒钟。
        </Text>
      </View>
      <Toaster class="max-w-sm self-end" offset={{ top: 56, right: 16, bottom: null }} />
    </View>
  );
}

function Root() {
  const blocking = () =>
    embeddedServerStatus() === "starting" &&
    getServerOverride() === null &&
    embeddedServerSupported();
  const ready = signal(!blocking());
  effect(() => {
    if (!ready() && !blocking()) ready.set(true);
  });
  return (
    <View class="flex-1">
      <If when={!ready()}>
        <StartupScreen />
      </If>
      <If when={ready()}>
        <App />
      </If>
    </View>
  );
}

initRouter();
restorePreferences();
restoreServerConfig()
  .then(() => {
    void startEmbeddedServer().catch(() => {});
    mount(Root);
  })
  .catch(() => {
    void startEmbeddedServer().catch(() => {});
    mount(Root);
  });
