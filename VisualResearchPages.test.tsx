import { expect, open, test, type App, type ColorScheme, type LayoutFrame, type LayoutTreeNode } from "nsh/test";
import { SERVER_BASE_KEY } from "./src/server-config";
import { captureVisual } from "./VisualTestCapture";
import { API, researchRoutes } from "./VisualResearchPages.support";
import { screeningRoutes, screeningCheck, screeningResult, screeningRun } from "./VisualResearchPages.fixtures";
import { dataBranches } from "./VisualResearchPages.data";

// NSH API docs: .nsh/types/nsh/test.d.ts (network, screenshot, layout,
// setViewport, scroll). Unlisted requests FAIL, never fall back to live network.
const ROOT = "screenshots/full-ui-2027-01-01/research";
type Page = "home" | "data" | "screener" | "usage" | "login" | "gallery" | "404";
const content: Record<Page, string> = { home: "75 分", data: "1,728.00", screener: "双低选股", usage: "gpt-4o-mini", login: "输入管理员密码", gallery: "语义色板", "404": "页面未找到" };
const nav: Partial<Record<Page, string>> = { data: "数据中心", screener: "智能选股", usage: "Token 用量" };
async function launch(page: Page, colorScheme: ColorScheme = "light", setup = false): Promise<App> {
  const entry = page === "gallery" ? "./VisualResearchPages.Gallery.tsx" : page === "404" ? "./VisualResearchPages.NotFound.tsx" : "./App.tsx";
  const app = await open(entry, {
    platform: "macos", width: 1280, height: 820, colorScheme, locale: "zh-CN",
    storage: { [SERVER_BASE_KEY]: API, "dsa.appearance.v1": colorScheme, "dsa.language.v1": "zh-CN" },
    network: { ...researchRoutes(page === "login", setup), ...dataBranches, ...screeningRoutes(),
      [`GET ${API}/api/v1/screening/status`]: { body: { enabled: true, available: true, engine: "screening-core", contract_version: "v1", version: "0.2.0", strategy_count: 1, supported_markets: ["cn"], runs_persisted: 1 } },
      [`GET ${API}/api/v1/screening/hotspots?top=10`]: { body: { enabled: true, provider_used: "eastmoney", hotspot_count: 1, hotspots: [{ rank: 1, code: "300750", name: "宁德时代", score: 95 }], message: "" } },
      [`POST ${API}/api/v1/screening/screen/check`]: { body: screeningCheck },
      [`POST ${API}/api/v1/screening/screen`]: { body: screeningResult },
      [`GET ${API}/api/v1/screening/history/run-1`]: { body: screeningRun },
      [`GET ${API}/api/v1/history/1`]: { body: { id: 1, stock_code: "600519", stock_name: "贵州茅台", operation_advice: "买入", sentiment_score: 75, analysis_summary: "趋势向好" } },
      [`GET ${API}/api/v1/history/1/markdown`]: { body: { content: "# 贵州茅台分析\n\n趋势向好，建议关注量能。\n\n" + "MarkdownLongLine_".repeat(32) } },
    },
  });
  const label = nav[page];
  if (label) await app.press(`label:${label}`);
  await app.waitFor(setup ? "设置管理员密码" : content[page]);
  return app;
}
function noMutations(app: App) {
  expect(app.requests().filter((request) => request.method !== "GET")).toEqual([]);
}
async function capture(app: App, name: string, required: string) {
  await app.waitFor(required);
  expect(app.texts().join(" ")).toContain(required);
  await captureVisual(app, `${ROOT}/${name}.png`);
}
for (const page of ["home", "data", "screener", "usage", "login", "gallery", "404"] as const) {
  for (const scheme of ["light", "dark"] as const) {
    test(`capture ${page} ${scheme}`, async () => {
      const app = await launch(page, scheme);
      await capture(app, `${page}-${scheme}-1280x820`, content[page]);
      await app.setViewport(960, 640);
      await capture(app, `${page}-${scheme}-960x640`, content[page]);
      noMutations(app);
    }, 60000);
  }
}
const branches: { page: Page; tab: string; required: string; action?: string }[] = [
  { page: "home", tab: "决策信号", required: "自选关注" },
  { page: "home", tab: "分析任务", required: "task-1" },
  { page: "data", tab: "数据概览", required: "daily_bars" },
  { page: "data", tab: "情报", required: "茅台发布年报" },
  { page: "data", tab: "市场情绪", required: "情绪偏暖" },
  { page: "screener", tab: "硬过滤检查", required: "存在未通过条件", action: "label:检查硬过滤条件" },
  { page: "screener", tab: "运行选股", required: "示例银行", action: "label:运行选股" },
  { page: "screener", tab: "历史记录", required: "示例银行", action: "label:查看选股运行 run-1" },
  { page: "gallery", tab: "表单", required: "输入控件" },
  { page: "gallery", tab: "数据与反馈", required: "提示条" },
  { page: "gallery", tab: "弹层", required: "浮层与菜单" },
];
for (const branch of branches) {
  test(`capture branch ${branch.page} ${branch.tab}`, async () => {
    const app = await launch(branch.page);
    await app.press(branch.tab === "历史记录" ? "text:历史记录" : `role:tab[${branch.tab}]`);
    if (branch.action) await app.press(branch.action);
    await capture(app, `${branch.page}-${branch.tab}-light-1280x820`, branch.required);
    const posts = app.requests().filter((request) => request.method !== "GET");
    expect(posts.every((request) => request.url === `${API}/api/v1/screening/screen/check` || request.url === `${API}/api/v1/screening/screen`)).toBe(true);
  }, 60000);
}
test("capture login first setup", async () => {
  const app = await launch("login", "light", true);
  await capture(app, "login-first-setup-light-1280x820", "设置管理员密码");
  noMutations(app);
}, 60000);

// Defect gates are deliberately separate from capture: a red gate must not
// suppress screenshots for other routes. No expected-failure/skip masking.
for (const [page, last] of [["home", "分析任务"], ["data", "市场情绪"], ["screener", "历史记录"], ["gallery", "弹层"]] as const) {
  test(`diagnostic last tab reachable ${page} 960`, async () => {
    const app = await launch(page);
    await app.setViewport(960, 640);
    const selector = page === "screener" ? "text:历史记录" : `role:tab[${last}]`;
    const frame = app.layout(selector);
    console.log(`TAB ${page}: ${JSON.stringify(frame)}`);
    expect(frame).not.toBe(null);
    expect(frame?.clipped).toBe(false);
    expect((frame?.x ?? Infinity) + (frame?.width ?? Infinity)).toBeLessThanOrEqual(960);
    await app.press(selector);
    if (page === "screener") await app.waitFor("run-1");
    else expect(app.accessibility(selector)?.selected).toBe(true);
  }, 60000);
}
test("diagnostic usage model header and numerical columns 960", async () => {
  const app = await launch("usage");
  await app.setViewport(960, 640);
  function rowAt(nodes: LayoutTreeNode[], target: LayoutFrame): LayoutTreeNode | null {
    for (const node of nodes) {
      if (node.children.some((child) => child.type === "text" && child.frame.x === target.x && child.frame.y === target.y && child.frame.width === target.width && child.frame.height === target.height)) return node;
      const found = rowAt(node.children, target);
      if (found) return found;
    }
    return null;
  }
  const headerAnchor = app.layout("text:模型");
  const valueAnchor = app.layout("text:620");
  const header = headerAnchor ? rowAt(app.layoutTree(), headerAnchor) : null;
  const values = valueAnchor ? rowAt(app.layoutTree(), valueAnchor) : null;
  console.log(`USAGE HEADER ROW ${JSON.stringify(header)}`);
  console.log(`USAGE VALUE ROW ${JSON.stringify(values)}`);
  await captureVisual(app, `${ROOT}/usage-model-diagnostic-960x640.png`);
  expect(header).not.toBe(null);
  expect(values).not.toBe(null);
  const headers = header?.children.filter((node) => node.type === "text") ?? [];
  const cells = values?.children.filter((node) => node.type === "text") ?? [];
  expect(headers.length).toBe(6);
  expect(cells.length).toBe(6);
  for (const row of [headers, cells]) {
    for (const cell of row) {
      expect(cell.clipped).toBe(false);
      expect(cell.frame.y).toBe(row[0].frame.y);
      expect(cell.frame.x + cell.frame.width).toBeLessThanOrEqual(960);
    }
  }
}, 60000);
test("diagnostic markdown long line stays inside viewport", async () => {
  const app = await launch("home");
  await app.press("role:tab[分析任务]");
  await app.press("label:查看报告 1");
  await app.waitFor("text:贵州茅台分析");
  await app.setViewport(960, 640);
  const selector = "text:" + "MarkdownLongLine_".repeat(32);
  await app.scroll("text:贵州茅台分析", 300);
  const frame = app.layout(selector);
  console.log(`MARKDOWN LONG LINE ${JSON.stringify(frame)}`);
  await captureVisual(app, `${ROOT}/home-markdown-long-line-960x640.png`);
  expect(frame).not.toBe(null);
  expect((frame?.x ?? Infinity) + (frame?.width ?? Infinity)).toBeLessThanOrEqual(960);
  // 544 monospace characters cannot fit in 886pt at 12px. A single
  // 16pt line in a vertical-only Scroll means the raw report is truncated,
  // not readable by wrapping or horizontal scrolling.
  expect(frame?.height ?? 0).toBeGreaterThan(16);
}, 60000);
