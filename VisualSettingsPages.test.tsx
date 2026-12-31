import { expect, open, test, type App, type StubResponse } from "nsh/test";
import { SERVER_BASE_KEY } from "./src/server-config";
import { captureVisual } from "./VisualTestCapture";

const API = "http://127.0.0.1:8000";
const SHOTS = "screenshots/full-ui-2027-01-01/settings";
const auth = { authEnabled: true, loggedIn: true, passwordSet: true, passwordChangeable: true, setupState: "enabled" };
const fields = [{ key: "llm.model", type: "string", required: true, secret: false, default: "", description: "LLM model" }];
// Copied only the necessary read-only fixtures from App.test.tsx. No live fallback:
// an unlisted request fails, and every capture also audits the request log.
const routes: Record<string, StubResponse> = {
  [`GET ${API}/api/v1/alerts/rules?page_size=100`]: { body: { items: [], total: 0, page: 1, page_size: 100 } },
  [`GET ${API}/api/v1/auth/status`]: { body: auth },
  [`GET ${API}/api/auth/status`]: { body: auth },
  [`GET ${API}/api/health`]: { body: { status: "ok", version: "0.1.0", uptimeSeconds: 3660, timestamp: "2027-01-01T10:00:00Z" } },
  [`GET ${API}/api/v1/plugins`]: { body: {
    statuses: [{ id: "market.tencent", name: "腾讯行情", version: "0.1.0", state: "running", enabled: true, capabilities: [], requires: [], provides: ["market.provider"], providers: ["quote", "history"] }],
    startup_order: ["market.tencent"],
  } },
  [`GET ${API}/api/v1/history?limit=5`]: { body: { items: [], total: 0, page: 1, limit: 5 } },
  [`GET ${API}/api/v1/stocks/watchlist`]: { body: { stock_codes: [], message: "暂无自选" } },
  [`GET ${API}/api/v1/analysis/tasks?limit=20`]: { body: { items: [], total: 0 } },
  [`GET ${API}/api/v1/system/config`]: { body: { config_version: "v1", items: [{ key: "llm.model", value: "gpt-4o-mini", is_masked: false, raw_value_exists: true }], values: { "llm.model": "gpt-4o-mini" }, schema: { fields } } },
  [`GET ${API}/api/v1/system/config/schema`]: { body: { version: "v1", fields } },
  [`GET ${API}/api/v1/system/doctor`]: { body: {
    generated_at: "2027-01-01T10:00:00Z", ok: true,
    storage: { path: "/fixture/dsa.db", migrations_applied: 5, integrity_ok: true },
    checks: [{ id: "storage", status: "ok", message: "SQLite integrity check passed" }, { id: "llm", status: "ok", message: "1 provider(s) ready" }],
  } },
  [`GET ${API}/api/v1/system/scheduler/status`]: { body: { running: false, enabled: true, scheduler: "in-process", interval_minutes: 30, last_run_at: "2027-01-01T09:30:00Z", next_run_at: "2027-01-01T10:30:00Z", stats: {}, last_error: null } },
  [`GET ${API}/api/v1/notify/channels`]: { body: { channels: [{ id: "wecom", display_name: "企业微信机器人", configured: true }, { id: "email", display_name: null, configured: false }] } },
  [`GET ${API}/api/v1/agent/status`]: { body: { backend: "llm-core", available: true, experimental: false, version: "0.1.0", error_code: null, message: "1 provider(s) ready" } },
  [`GET ${API}/api/v1/agent/models`]: { body: { models: [{ deployment_id: "openai:gpt-4o-mini", model: "gpt-4o-mini", provider: "openai", source: "openai", api_base: "https://api.openai.com/v1", is_primary: true, is_fallback: false }] } },
};

const sections = [
  { id: "overview", label: "概览", content: ["1 时 1 分 0 秒", "label:当前密码"] },
  { id: "plugins", label: "插件中心", content: ["插件由系统统一管理", "label:搜索插件"] },
  { id: "system-config", label: "系统配置", content: ["llm.model", "label:配置值 llm.model"] },
  { id: "system-ops", label: "系统运维", content: ["系统诊断", "整体正常"] },
  { id: "appearance", label: "外观", content: ["本机偏好", "label:外观"] },
  { id: "server", label: "服务器连接", content: ["当前生效地址", "服务模式"] },
  { id: "notifications", label: "通知渠道", content: ["企业微信机器人", "邮件"] },
  { id: "integrations", label: "LLM 与数据源", content: ["GPT-4o mini", "LLM 服务"] },
  { id: "legacy-import", label: "旧数据导入", content: ["label:旧版工作区路径", "导入流程：扫描 → 校验 → 确认导入"] },
  { id: "about", label: "关于", content: ["Daily Stock Analysis", "MIT License"] },
] as const;

async function start(colorScheme: "light" | "dark", width: number, height: number, longConfig = false): Promise<App> {
  const app = await open("./App.tsx", {
    platform: "macos", width, height, colorScheme, locale: "zh-CN",
    storage: { [SERVER_BASE_KEY]: API, "dsa.appearance.v1": colorScheme, "dsa.language.v1": "zh-CN" },
    network: longConfig ? { ...routes, [`GET ${API}/api/v1/system/config`]: { body: {
      config_version: "v1", items: Array.from({ length: 12 }, (_, index) => ({ key: index === 0 ? "llm.model" : `fixture.option.${index}`, value: "visual-only", is_masked: false, raw_value_exists: true })),
    } } } : routes,
  });
  if (width === 960) await app.press("label:打开导航");
  await app.press("label:系统设置");
  return app;
}

async function navigate(app: App, label: string, width: number) {
  if (width === 960) {
    await app.press("label:设置分组");
    await app.press(`role:option[${label}]`);
  } else {
    await app.press(`role:tab[${label}]`);
  }
}

function audit(app: App) {
  expect(app.requests().filter((request) => request.method !== "GET" || routes[`GET ${request.url}`] === undefined)).toEqual([]);
}

const clipping: { page: string; clipped: boolean | undefined }[] = [];

// Image collection deliberately precedes the independent defect assertions.
// Run: nsh test VisualSettingsPages.test.tsx --target macos --headless
for (const color of ["light", "dark"] as const) {
  for (const [width, height] of [[1280, 820], [960, 640]] as const) {
    for (const section of sections) {
      test(`capture ${section.id} ${color} ${width}x${height}`, async () => {
        const app = await start(color, width, height);
        await navigate(app, section.label, width);
        for (const selector of section.content) {
          await app.waitFor(selector);
          expect(app.shows(selector)).toBe(true);
        }
        clipping.push({ page: `${section.id}-${color}-${width}x${height}`, clipped: app.layout(section.content[0])?.clipped });
        const path = [SHOTS, `${section.id}-${color}-${width}x${height}.png`].join("/");
        await captureVisual(app, path);
        audit(app);
        console.log(`CAPTURE ${path}`);
      });
    }
  }
}

for (const color of ["light", "dark"] as const) {
  test(`diagnose shared Scroll retention ${color} wide`, async () => {
    const app = await start(color, 1280, 820, true);
    await navigate(app, "系统运维", 1280);
    await app.waitFor("系统诊断");
    const baseline = app.layout("系统诊断");
    await navigate(app, "系统配置", 1280);
    await app.waitFor("llm.model");
    const before = app.layout("role:tab[系统配置]");
    await app.scroll("llm.model", 450);
    const scrolled = app.layout("role:tab[系统配置]");
    await captureVisual(app, [SHOTS, `scroll-config-${color}-1280x820.png`].join("/"));
    // Existing shell search calls openSettingsSection while staying on settings;
    // unlike leaving the route, it preserves the shared Scroll being diagnosed.
    await app.type("label:全局搜索", "系统运维");
    await app.submit("label:全局搜索");
    const after = app.layout("系统诊断");
    await captureVisual(app, [SHOTS, `scroll-switched-${color}-1280x820.png`].join("/"));
    console.log(`SCROLL ${color} ${JSON.stringify({ baseline, before, scrolled, after })}`);
    audit(app);
    expect(baseline).not.toBeNull();
    expect(scrolled?.y).toBeLessThan(before?.y ?? -Infinity);
    expect(after).not.toBeNull();
    expect(after?.y).toBe(baseline?.y);
    expect(after?.clipped).toBe(false);
  });
}

test("diagnose primary content clipping after all images are saved", () => {
  console.log(`CLIPPING ${JSON.stringify(clipping.filter((item) => item.clipped !== false))}`);
  expect(clipping).toHaveLength(40);
  expect(clipping.filter((item) => item.clipped !== false)).toEqual([]);
});

for (const color of ["light", "dark"] as const) {
  test(`diagnose shared Scroll retention ${color} narrow`, async () => {
    const app = await start(color, 960, 640, true);
    await navigate(app, "系统运维", 960);
    await app.waitFor("系统诊断");
    const baseline = app.layout("系统诊断");
    await navigate(app, "系统配置", 960);
    await app.waitFor("llm.model");
    const before = app.layout("label:设置分组");
    // A shallow scroll keeps the actual Select reachable without resetting Scroll.
    await app.scroll("llm.model", 80);
    const scrolled = app.layout("label:设置分组");
    await captureVisual(app, [SHOTS, `scroll-config-${color}-960x640.png`].join("/"));
    await navigate(app, "系统运维", 960);
    const after = app.layout("系统诊断");
    await captureVisual(app, [SHOTS, `scroll-switched-${color}-960x640.png`].join("/"));
    console.log(`SCROLL narrow ${color} ${JSON.stringify({ baseline, before, scrolled, after })}`);
    audit(app);
    expect(scrolled?.y).toBeLessThan(before?.y ?? -Infinity);
    expect(after).not.toBeNull();
    expect(after?.y).toBe(baseline?.y);
    expect(after?.clipped).toBe(false);
  });
}
