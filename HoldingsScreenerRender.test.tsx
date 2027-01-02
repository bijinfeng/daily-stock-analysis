import { expect, open, test, type App } from "nsh/test";
import { SERVER_BASE_KEY } from "./src/server-config";
import { routes } from "./PortfolioSignalUiFixes.support";
import { screeningRoutes, screeningRun } from "./VisualResearchPages.fixtures";
import { captureVisual } from "./VisualTestCapture";

const API = "http://127.0.0.1:8000";
function fits(frame: { x: number; width: number } | null, width: number) {
  return !!frame && frame.width > 0 && frame.x >= -1 && frame.x + frame.width <= width + 1;
}
function ring(app: App, selector: string) {
  return app.viewStyle(selector)?.boxShadow?.some(layer => layer.spread > 0) ?? false;
}
async function tabTo(app: App, selector: string) {
  for (let i = 0; i < 70 && !ring(app, selector); i += 1) await app.keyboard.press("tab");
  expect(ring(app, selector)).toBe(true);
}
async function launch(path: string, width: number, colorScheme: "light" | "dark") {
  return open("./LegacyRoutesHarness.tsx", {
    platform: "macos", width, height: 640, colorScheme, locale: "zh-CN",
    host: { params: { url: `https://app.invalid/console/${path}`, deploymentBase: "/console/" } },
    storage: { [SERVER_BASE_KEY]: API, "dsa.language.v1": "zh-CN", "dsa.appearance.v1": colorScheme },
    network: {
      ...routes,
      ...screeningRoutes(),
      [`GET ${API}/api/v1/portfolio/snapshot?*`]: { body: { ...(routes[`GET ${API}/api/v1/portfolio/snapshot?cost_method=fifo`].body as Record<string, unknown>), account_id: 1, cost_method: "avg", as_of: "2026-12-01" } },
      [`GET ${API}/api/v1/portfolio/risk?*`]: { body: { ...(routes[`GET ${API}/api/v1/portfolio/risk?cost_method=fifo`].body as Record<string, unknown>), account_id: 1, cost_method: "avg", as_of: "2026-12-01" } },
      [`GET ${API}/api/v1/portfolio/trades?*`]: { body: { ...(routes[`GET ${API}/api/v1/portfolio/trades?page=1&page_size=20`].body as Record<string, unknown>), page: 2, total: 42 } },
      [`GET ${API}/api/v1/screening/runs/run-1`]: { body: screeningRun },
      [`GET ${API}/api/v1/screening/history/run-1`]: { body: screeningRun },
      [`GET ${API}/api/v1/screening/status`]: { body: { enabled: true, available: true, engine: "builtin", version: "1", strategy_count: 1, runs_persisted: 1, supported_markets: ["cn"] } },
      [`GET ${API}/api/v1/screening/hotspots?*`]: { body: { industries: [], concepts: [] } },
    },
  });
}

// Layout-only full-suite execution is useful but never reported as rendered
// evidence. Run with --target macos --headless and inspect the emitted PNGs.
for (const colorScheme of ["light", "dark"] as const) {
  for (const width of [375, 960]) {
    test(`holdings rendered applied filters and account dialog ${colorScheme} ${width}`, async () => {
      const app = await launch("portfolio?tab=trades&account_id=1&cost_method=avg&as_of=2026-12-01&page=2", width, colorScheme);
      await app.waitFor("label:持仓账户");
      await app.waitUntil(() => app.requests().some(r => r.url.includes("/portfolio/trades?") && r.url.includes("page=2")));
      expect(app.accessibility("role:tab[交易流水]")?.selected).toBe(true);
      for (const endpoint of ["snapshot", "risk"]) {
        expect(app.requests().some(r => r.url.includes(`/portfolio/${endpoint}?`) && r.url.includes("account_id=1") && r.url.includes("cost_method=avg") && r.url.includes("as_of=2026-12-01"))).toBe(true);
      }
      expect(app.requests().filter(r => r.url.includes("/portfolio/trades?")).every(r => !r.url.includes("as_of="))).toBe(true);
      for (const label of ["持仓账户", "成本法"]) expect(fits(app.layout(`label:${label}`), width)).toBe(true);
      console.log("RENDER", colorScheme, width, "holdings-filters", JSON.stringify(await captureVisual(app, `/tmp/dsa-holdings-screener-holdings-${colorScheme}-${width}.png`)));
      await tabTo(app, "label:新建账户");
      expect(app.layout("label:新建账户")?.height).toBe(28);
      console.log("RENDER", colorScheme, width, "holdings-focus", JSON.stringify(await captureVisual(app, `/tmp/dsa-holdings-screener-holdings-focus-${colorScheme}-${width}.png`)));
      await app.keyboard.press("enter");
      await app.waitFor("role:dialog");
      expect(fits(app.layout("role:dialog"), width)).toBe(true);
      console.log("RENDER", colorScheme, width, "holdings-dialog", JSON.stringify(await captureVisual(app, `/tmp/dsa-holdings-screener-holdings-dialog-${colorScheme}-${width}.png`)));
      await app.keyboard.press("escape");
      await app.waitFor("role:dialog", { state: "gone" });
      await app.keyboard.press("enter");
      await app.waitFor("role:dialog");
      await app.keyboard.press("escape");
      expect(app.requests().filter(r => r.method !== "GET")).toEqual([]);
    });
    test(`screener rendered history catalogue and saved views ${colorScheme} ${width}`, async () => {
      const app = await launch("screening?tab=history&strategy=dual_low&run_id=run-1", width, colorScheme);
      await app.waitFor("label:查看选股运行 run-1");
      expect(app.accessibility("role:tab[历史记录]")?.selected).toBe(true);
      const description = app.layout("text:按策略包对行情+基本面快照做硬过滤、因子评分、风险与组合约束，并保存每次运行。");
      console.log("SCREENER_HEADER", colorScheme, width, JSON.stringify(description));
      expect(description).not.toBe(null);
      expect(fits(description, width)).toBe(true);
      expect(description?.clipped).toBe(false);
      console.log("RENDER", colorScheme, width, "screener-header", JSON.stringify(await captureVisual(app, `/tmp/dsa-holdings-screener-header-${colorScheme}-${width}.png`)));
      await app.scroll("label:查看选股运行 run-1", 500);
      expect(fits(app.layout("label:查看选股运行 run-1"), width)).toBe(true);
      console.log("RENDER", colorScheme, width, "screener-history", JSON.stringify(await captureVisual(app, `/tmp/dsa-holdings-screener-history-${colorScheme}-${width}.png`)));
      await app.press("role:tab[策略库]");
      await app.waitFor("label:搜索策略");
      for (const label of ["策略市场", "搜索策略", "查看策略 双低选股"]) expect(fits(app.layout(`label:${label}`), width)).toBe(true);
      await tabTo(app, "label:查看策略 双低选股");
      await app.keyboard.press("enter");
      expect(app.accessibility("label:查看策略 双低选股")?.expanded).toBe(true);
      console.log("RENDER", colorScheme, width, "screener-strategy", JSON.stringify(await captureVisual(app, `/tmp/dsa-holdings-screener-strategy-${colorScheme}-${width}.png`)));
      await app.press("label:展开保存的视图");
      expect(fits(app.layout("label:视图名称"), width)).toBe(true);
      console.log("RENDER", colorScheme, width, "screener-saved-views", JSON.stringify(await captureVisual(app, `/tmp/dsa-holdings-screener-views-${colorScheme}-${width}.png`)));
      expect(app.requests().filter(r => r.method !== "GET")).toEqual([]);
    });
  }
}
