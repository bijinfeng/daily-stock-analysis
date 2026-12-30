import { mount, signal } from "nsh";
import { Toaster, toast } from "nsh-ui";
import { NotFoundPage, Shell, PlaceholderPage } from "./src/chrome";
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
import { initRouter, navigate, route, unknownRoute } from "./src/router";
import { restorePreferences } from "./src/store";

function App() {
  const query = signal("");
  const refreshing = signal(false);
  const dataRefreshTick = signal(0);

  const refresh = () => {
    if (refreshing()) return;
    refreshing.set(true);
    dataRefreshTick.set(dataRefreshTick() + 1);
    setTimeout(() => {
      refreshing.set(false);
      toast(route() === "data" ? "行情已刷新" : "已刷新", { kind: "success" });
    }, 300);
  };

  const page = () => {
    if (unknownRoute()) return <NotFoundPage />;
    switch (route()) {
      case "home":
        return (
          <HomePage
            query={query()}
            refreshTick={dataRefreshTick()}
            onQuery={(value) => query.set(value)}
            onPick={(value) => {
              navigate("agent");
              query.set(value);
            }}
            onOpenAgent={() => navigate("agent")}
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
