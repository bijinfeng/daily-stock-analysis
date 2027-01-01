import { open, type App, type ColorScheme, type OpenOptions, type StubResponse } from "nsh/test";
import { SERVER_BASE_KEY } from "./src/server-config";
import { API, researchRoutes } from "./VisualResearchPages.support";
import { dataBranches } from "./VisualResearchPages.data";
import { screeningRoutes } from "./VisualResearchPages.fixtures";

export const longLine = "MarkdownLongLine_".repeat(32);
export type Startup = { authResponse: Promise<StubResponse>; embeddedStart: Promise<string> };
export function launchOptions(scheme: ColorScheme, startup?: Startup): OpenOptions {
  return {
    platform: "macos", width: 1280, height: 820, colorScheme: scheme, locale: "zh-CN",
    // Only headless controlled tests replace native startup. Normal launches
    // omit modules entirely so the same fixture also runs on a native host.
    ...(startup ? { modules: { "dsa-native": { "EmbeddedServer.start": () => startup.embeddedStart } } } : {}),
    storage: { [SERVER_BASE_KEY]: API, "dsa.appearance.v1": scheme, "dsa.language.v1": "zh-CN" },
    network: {
      ...researchRoutes(), ...dataBranches, ...screeningRoutes(),
      [`GET ${API}/api/v1/screening/status`]: { body: { enabled: true, available: true, engine: "screening-core", contract_version: "v1", version: "0.2.0", strategy_count: 1, supported_markets: ["cn"], runs_persisted: 1 } },
      [`GET ${API}/api/v1/screening/hotspots?top=10`]: { body: { enabled: true, hotspots: [], hotspot_count: 0 } },
      [`GET ${API}/api/v1/history/1`]: { body: { id: 1, stock_code: "600519", stock_name: "贵州茅台", sentiment_score: 75, analysis_summary: "趋势向好" } },
      [`GET ${API}/api/v1/history/1/markdown`]: { body: { content: `# 贵州茅台分析\n\n趋势向好，建议关注量能。\n\n${longLine}\n\n报告阅读终点` } },
      ...(startup ? {
        [`GET ${API}/api/v1/auth/status`]: () => startup.authResponse,
        [`GET ${API}/api/auth/status`]: () => startup.authResponse,
      } : {}),
    },
  };
}
export async function launch(scheme: ColorScheme, startup?: Startup, onOpened?: (app: App) => void): Promise<App> {
  const app = await open("./App.tsx", launchOptions(scheme, startup));
  onOpened?.(app);
  await app.waitFor("role:tab[分析任务]");
  return app;
}
