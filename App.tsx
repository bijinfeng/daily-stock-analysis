import { mount, signal } from "nsh";
import { Toaster, toast } from "nsh-ui";
import { Shell, PlaceholderPage } from "./src/chrome";
import { HomePage } from "./src/workspace";
import { DataPage } from "./src/data-page";
import { LoginPage } from "./src/pages/login-page";
import { SettingsPage } from "./src/pages/settings-page";
import { AlertsPage } from "./src/pages/alerts-page";
import { AgentPage } from "./src/pages/agent-page";
import { BacktestPage } from "./src/pages/backtest-page";
import { GalleryPage } from "./src/pages/gallery-page";
import { HoldingsPage } from "./src/pages/holdings-page";
import { ScreenerPage } from "./src/pages/screener-page";
import { SignalsPage } from "./src/pages/signals-page";
import { UsagePage } from "./src/pages/usage-page";
import { initRouter, navigate, route } from "./src/router";
import { restorePreferences } from "./src/store";

function App() {
  const query = signal("");
  const submitMessage = signal("");
  const refreshing = signal(false);
  const dataRefreshTick = signal(0);

  const submit = () => {
    const value = query().trim();
    if (!value) {
      submitMessage.set("请输入股票代码或名称");
      return;
    }
    submitMessage.set(`已记录本地草稿：${value}`);
    toast(`已创建分析草稿：${value}`, { kind: "success" });
  };

  const refresh = () => {
    if (refreshing()) return;
    refreshing.set(true);
    if (route() === "data") {
      dataRefreshTick.set(dataRefreshTick() + 1);
    }
    setTimeout(() => {
      refreshing.set(false);
      toast(
        route() === "data" ? "行情已刷新" : "示例行情已刷新",
        { kind: "success", description: route() === "data" ? undefined : "当前展示的是本地示例数据。" },
      );
    }, 700);
  };

  const page = () => {
    switch (route()) {
      case "home":
        return (
          <HomePage
            query={query()}
            submitMessage={submitMessage()}
            onQuery={(value) => query.set(value)}
            onSubmit={submit}
            onPick={(value) => {
              navigate("agent");
              query.set(value);
            }}
            onOpenAgent={() => navigate("agent")}
            onRunScan={() => navigate("screener")}
          />
        );
      case "data":
        return <DataPage refreshTick={dataRefreshTick()} />;
      case "alerts":
        return <AlertsPage />;
      case "agent":
        return <AgentPage />;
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
        return <LoginPage onEnter={() => navigate("home")} />;
      default:
        return <PlaceholderPage route={route()} />;
    }
  };

  return (
    <Shell onRefresh={refresh} refreshing={refreshing()}>
      {page()}
      <Toaster />
    </Shell>
  );
}

initRouter();
restorePreferences();
mount(App);
