import { expect, open, test, type App, type ColorScheme } from "nsh/test";
import { SERVER_BASE_KEY } from "./src/server-config";
import { API, researchRoutes } from "./VisualResearchPages.support";
import { dataBranches } from "./VisualResearchPages.data";
import { screeningRoutes } from "./VisualResearchPages.fixtures";
import { captureVisual } from "./VisualTestCapture";

const longLine = "MarkdownLongLine_".repeat(32);
const root = "screenshots/full-ui-2027-01-01/research-fixes";
async function launch(scheme: ColorScheme): Promise<App> {
  return open("./App.tsx", {
    platform: "macos", width: 1280, height: 820, colorScheme: scheme, locale: "zh-CN",
    storage: { [SERVER_BASE_KEY]: API, "dsa.appearance.v1": scheme, "dsa.language.v1": "zh-CN" },
    network: {
      ...researchRoutes(), ...dataBranches, ...screeningRoutes(),
      [`GET ${API}/api/v1/screening/status`]: { body: { enabled: true, available: true, engine: "screening-core", contract_version: "v1", version: "0.2.0", strategy_count: 1, supported_markets: ["cn"], runs_persisted: 1 } },
      [`GET ${API}/api/v1/screening/hotspots?top=10`]: { body: { enabled: true, hotspots: [], hotspot_count: 0 } },
      [`GET ${API}/api/v1/history/1`]: { body: { id: 1, stock_code: "600519", stock_name: "贵州茅台", sentiment_score: 75, analysis_summary: "趋势向好" } },
      [`GET ${API}/api/v1/history/1/markdown`]: { body: { content: `# 贵州茅台分析\n\n趋势向好，建议关注量能。\n\n${longLine}\n\n报告阅读终点` } },
    },
  });
}
function noWrites(app: App) {
  expect(app.requests().filter((request) => request.method !== "GET")).toEqual([]);
}
for (const scheme of ["light", "dark"] as const) {
  test(`report long paragraph fully readable 960 ${scheme}`, async () => {
    const app = await launch(scheme);
    await app.press("role:tab[分析任务]");
    await app.press("label:查看报告 1");
    await app.waitFor("text:贵州茅台分析");
    await app.setViewport(960, 640);
    await app.scroll("text:贵州茅台分析", 10000);
    const frame = app.layout(`text:${longLine}`);
    console.log(`REPORT ${scheme} ${JSON.stringify(frame)}`);
    expect(frame).not.toBe(null);
    expect(frame?.height ?? 0).toBeGreaterThan(16);
    expect(frame?.clipped).toBe(false);
    expect((frame?.x ?? Infinity) + (frame?.width ?? Infinity)).toBeLessThanOrEqual(960);
    const end = app.layout("text:报告阅读终点");
    expect(end).not.toBe(null);
    expect(end?.clipped).toBe(false);
    expect((end?.y ?? Infinity) + (end?.height ?? Infinity)).toBeLessThanOrEqual(640);
    await captureVisual(app, `${root}/report-${scheme}-960.png`);
    noWrites(app);
  }, 60000);
  test(`sentiment date help visible 960 ${scheme}`, async () => {
    const app = await launch(scheme);
    await app.press("label:数据中心");
    await app.press("role:tab[市场情绪]");
    await app.setViewport(960, 640);
    await app.scroll("text:生成情绪叙述（可选日期）", 10000);
    const help = "格式 YYYY-MM-DD；留空优先使用最新情绪快照的交易日期，无快照时使用上方截止日期。";
    const frame = app.layout(`text:${help}`);
    expect(frame).not.toBe(null);
    expect(frame?.clipped).toBe(false);
    expect((frame?.x ?? Infinity) + (frame?.width ?? Infinity)).toBeLessThanOrEqual(960);
    expect(app.accessibility("label:叙述交易日期")?.label).toBe("叙述交易日期");
    await captureVisual(app, `${root}/date-help-${scheme}-960.png`);
    noWrites(app);
  }, 60000);
  test(`saved views disclosure native role and expanded state ${scheme}`, async () => {
    const app = await launch(scheme);
    await app.press("label:智能选股");
    await app.waitFor("双低选股");
    await app.setViewport(960, 640);
    expect(app.accessibility("label:展开保存的视图")?.role).toBe("button");
    expect(app.accessibility("label:展开保存的视图")?.expanded).toBe(false);
    await app.press("label:展开保存的视图");
    expect(app.accessibility("label:收起保存的视图")?.expanded).toBe(true);
    expect(app.shows("label:视图名称")).toBe(true);
    await captureVisual(app, `${root}/saved-views-${scheme}-960.png`);
    await app.press("label:收起保存的视图");
    expect(app.accessibility("label:展开保存的视图")?.expanded).toBe(false);
    expect(app.shows("label:视图名称")).toBe(false);
    noWrites(app);
  }, 60000);
}
for (const scheme of ["light", "dark"] as const) {
test(`gallery keeps size typography and accurate large label ${scheme}`, async () => {
  const app = await open("./VisualResearchPages.Gallery.tsx", { platform: "macos", width: 960, height: 640, colorScheme: scheme, storage: { [SERVER_BASE_KEY]: API, "dsa.appearance.v1": scheme }, network: researchRoutes() });
  expect(app.shows("text:触屏")).toBe(false);
  expect(app.shows("text:大号")).toBe(true);
  expect(app.spanStyle("text:紧凑").fontSize).toBeGreaterThan(app.spanStyle("text:超小").fontSize ?? 0);
  await captureVisual(app, `${root}/gallery-${scheme}-960.png`);
  noWrites(app);
});
}
