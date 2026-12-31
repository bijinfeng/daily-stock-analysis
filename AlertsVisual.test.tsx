import { expect, open, test, type LayoutFrame, type LayoutTreeNode, type StubResponse } from "nsh/test";
import { SERVER_BASE_KEY } from "./src/server-config";
import { captureVisual } from "./VisualTestCapture";

const API = "http://127.0.0.1:8000";
const emptyRules = { items: [], total: 0, page: 1, page_size: 100 };
const routes: Record<string, StubResponse> = {
  [`GET ${API}/api/v1/auth/status`]: { body: { authEnabled: false, loggedIn: true } },
  [`GET ${API}/api/health`]: { body: { status: "ok", version: "0.1.0", uptimeSeconds: 3600 } },
  [`GET ${API}/api/v1/plugins`]: { body: { statuses: [], startup_order: [] } },
  [`GET ${API}/api/v1/history?limit=5`]: { body: { items: [], total: 0, page: 1, limit: 5 } },
  [`GET ${API}/api/v1/stocks/watchlist`]: { body: { stock_codes: [], message: "暂无自选" } },
  [`GET ${API}/api/v1/analysis/tasks?limit=20`]: { body: { items: [], total: 0 } },
  [`GET ${API}/api/v1/alerts/rules?page_size=100`]: { body: emptyRules },
  [`GET ${API}/api/v1/alerts/triggers?page_size=50`]: { body: { ...emptyRules, page_size: 50 } },
  [`GET ${API}/api/v1/alerts/notifications?page_size=50`]: { body: { ...emptyRules, page_size: 50 } },
};

// The listbox is inside the popup's border. Measure the first wider ancestor
// rather than comparing the inner list's width with the trigger's outer frame.
function popupWidth(nodes: LayoutTreeNode[], list: LayoutFrame, ancestors: LayoutTreeNode[] = []): number | undefined {
  for (const node of nodes) {
    if (node.frame.x === list.x && node.frame.y === list.y && node.frame.width === list.width && node.frame.height === list.height) {
      return [...ancestors].reverse().find((parent) => parent.frame.width > list.width)?.frame.width;
    }
    const width = popupWidth(node.children, list, [...ancestors, node]);
    if (width !== undefined) return width;
  }
  return undefined;
}

// Run on the offscreen native renderer to produce real AppKit screenshots:
// nsh test AlertsVisual.test.tsx --target macos --headless
// All API responses are stubbed; this never creates or edits real rules.
for (const colorScheme of ["light", "dark"] as const) {
  test(`reviews the actual alerts page and form in ${colorScheme}`, async () => {
    const app = await open("./App.tsx", {
      platform: "macos",
      width: 1280,
      height: 820,
      colorScheme,
      locale: "zh-CN",
      storage: { [SERVER_BASE_KEY]: API, "dsa.appearance.v1": colorScheme, "dsa.language.v1": "zh-CN" },
      network: routes,
    });
    await app.press("label:提醒");
    await app.waitFor("还没有提醒规则");
    const headerButton = app.layout("label:新建提醒规则");
    const emptyButton = app.layout("role:button[新建规则]");
    expect(headerButton?.height).toBe(28);
    expect(emptyButton?.height).toBe(28);
    expect(headerButton?.clipped).toBe(false);
    expect(emptyButton?.clipped).toBe(false);
    await captureVisual(app, `screenshots/compact-alerts-${colorScheme}.png`);

    await app.press("label:新建提醒规则");
    await app.waitFor("label:新建提醒规则对话框");
    expect(app.layout("label:规则名称")?.height).toBe(28);
    expect(app.layout("label:提醒目标")?.height).toBe(28);
    expect(app.layout("label:阈值")?.height).toBe(28);
    expect(app.layout("label:提醒类型")?.height).toBe(28);
    expect(app.layout("label:提醒方向")?.y).toBe(app.layout("label:阈值")?.y);
    expect(app.layout("label:规则名称")?.x).toBe(app.layout("label:提醒类型")?.x);
    expect(app.layout("label:规则名称")?.x).toBe(app.layout("label:提醒目标")?.x);
    await captureVisual(app, `screenshots/compact-alert-form-${colorScheme}.png`);

    await app.type("label:规则名称", "尺寸验收草稿（不保存）");
    expect(app.value("label:规则名称")).toBe("尺寸验收草稿（不保存）");
    await app.press("label:提醒类型");
    await app.waitFor("成交量放大");
    const listbox = app.layout("role:listbox");
    const trigger = app.layout("label:提醒类型");
    const surfaceWidth = listbox ? popupWidth(app.layoutTree(), listbox) : undefined;
    expect(surfaceWidth ?? 0).toBeGreaterThanOrEqual(trigger?.width ?? Infinity);
    await captureVisual(app, `screenshots/compact-alert-type-popup-${colorScheme}.png`);
    await app.press("涨跌幅");
    await app.waitFor("单日涨跌幅超过阈值");
    await app.press("label:提醒类型");
    await app.waitFor("成交量放大");
    await app.keyboard.press("escape");
    expect(app.shows("label:新建提醒规则对话框")).toBe(true);
    await app.keyboard.press("escape");
    expect(app.shows("label:新建提醒规则对话框")).toBe(false);

    await app.setViewport(960, 640);
    await app.waitFor("还没有提醒规则");
    expect(app.layout("label:新建提醒规则")?.clipped).toBe(false);
    await captureVisual(app, `screenshots/compact-alerts-min-${colorScheme}.png`);
    expect(app.requests().some((request) => request.method === "POST")).toBe(false);
  });
}
