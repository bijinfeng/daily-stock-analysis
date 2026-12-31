import { expect, open, test, type App } from "nsh/test";
import { SERVER_BASE_KEY } from "./src/server-config";
import { routes } from "./AgentUiFixes.support";
import { captureVisual } from "./VisualTestCapture";

const DIR = "screenshots/fixes-2027-01-01/agent";
const TRIGGER = "label:打开会话、策略与技能";
async function launch(scheme: "light" | "dark", width = 390, reducedMotion = false) {
  const app = await open("./App.tsx", {
    platform: "macos", width, height: 820, colorScheme: scheme, reducedMotion,
    locale: "zh-CN", network: {
      ...routes,
      "GET http://127.0.0.1:8000/api/v1/agent/chat/sessions/sess-1": { body: { messages: [{ role: "assistant", content: "已保存的测试分析" }] } },
    },
    storage: { [SERVER_BASE_KEY]: "http://127.0.0.1:8000", "dsa.appearance.v1": scheme, "dsa.language.v1": "zh-CN" },
  });
  if (app.shows("label:打开导航")) await app.press("label:打开导航");
  await app.press("label:策略问股");
  await app.waitFor("开始新的策略对话");
  return app;
}
function visible(app: App, selector: string, width: number) {
  const f = app.layout(selector);
  expect(!!f && !f.hidden && !f.clipped && f.x >= 0 && f.y >= 0 && f.width > 0 && f.x + f.width <= width && f.y + f.height <= 820).toBe(true);
  return f!;
}
for (const scheme of ["light", "dark"] as const) {
  test(`Agent narrow Sheet keyboard, strategy and draft ${scheme}`, async () => {
    const app = await launch(scheme);
    const input = visible(app, "label:策略问股输入", 390);
    const send = visible(app, "label:发送问题", 390);
    expect(input.width >= 160).toBe(true);
    console.log("AGENT_FIXED", scheme, JSON.stringify({ input, send }));
    await app.press(TRIGGER);
    await app.waitFor("历史会话");
    expect(app.accessibility("label:打开会话、策略与技能")?.expanded).toBe(true);
    visible(app, "label:选择策略 缠论结构", 390);
    expect(app.shows("可用技能")).toBe(true);
    expect(app.layout("label:打开会话 茅台趋势分析")!.height >= 28).toBe(true);
    await captureVisual(app, `${DIR}/sheet-${scheme}-390x820.png`);
    await app.keyboard.press("escape");
    await app.waitFor("历史会话", { state: "gone" });
    // Enter reopens only if the Sheet restored keyboard focus to its trigger.
    await app.keyboard.press("enter");
    await app.waitFor("历史会话");
    await app.back();
    await app.waitFor("历史会话", { state: "gone" });
    await app.press(TRIGGER);
    await app.press("label:选择策略 缠论结构");
    await app.waitFor("当前策略：缠论结构");
    await app.waitFor("历史会话", { state: "gone" });
    await app.type("label:策略问股输入", "600519 仅编辑，不发送");
    expect(app.value("label:策略问股输入")).toBe("600519 仅编辑，不发送");
    visible(app, "label:发送问题", 390);
    await captureVisual(app, `${DIR}/chat-${scheme}-390x820.png`);
    expect(app.requests().every(r => r.method === "GET")).toBe(true);
  });
}
test("Agent desktop sidebar remains 280 and compact input remains 28", async () => {
  const app = await launch("light", 1280);
  expect(app.shows(TRIGGER)).toBe(false);
  expect(app.layout("label:选择策略 缠论结构")!.width).toBe(280);
  expect(app.layout("label:策略问股输入")!.height).toBe(28);
});
test("Agent Sheet closes with reduced motion", async () => {
  const app = await launch("light", 390, true);
  await app.press(TRIGGER);
  await app.waitFor("历史会话");
  await app.back();
  await app.waitFor("历史会话", { state: "gone" });
  visible(app, "label:策略问股输入", 390);
});
