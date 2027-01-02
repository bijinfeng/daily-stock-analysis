import { expect, test, type App } from "nsh/test";
import { API } from "./SettingsUiFixes.support";
import { startPhaseTwo } from "./SettingsPhaseTwo.support";
import { captureVisual } from "./VisualTestCapture";

const SHOTS = "/tmp/phase2-ui-visual-20270102";
async function reveal(app: App, selector: string) {
  for (let i = 0; i < 20; i++) {
    const box = app.layout(selector);
    if (box && !box.clipped) return;
    await app.scroll(selector, (box?.y ?? 0) < 170 ? -180 : 180);
  }
  expect(app.layout(selector)?.clipped).toBe(false);
}

for (const color of ["light", "dark"] as const) {
  for (const [width, height] of [[1280, 820], [960, 640]] as const) {
    test(`phase two native settings ${color} ${width}x${height}`, async () => {
      const app = await startPhaseTwo({
        [`POST ${API}/api/v1/system/config/generation-backends/smoke-test`]: { body: { success: false, supported: false, error_code: "unsupported" } },
        [`POST ${API}/api/v1/system/config/llm/discover-models`]: { body: { success: true, models: ["fixture-discovered"], source: "remote" } },
      }, color, { width, height });
      await app.waitFor("部分生效");
      const prefix = `${SHOTS}/${color}-${width}x${height}`;
      await captureVisual(app, `${prefix}-top.png`);
      await reveal(app, "label:测试临时草稿");
      await app.press("label:测试临时草稿");
      await app.waitFor("草稿测试不支持（unsupported），未保存或应用。");
      await captureVisual(app, `${prefix}-draft-unsupported.png`);
      await reveal(app, "label:配置值 llm_provider");
      await app.press("label:配置值 llm_provider");
      await app.waitFor("role:option[fixture-b]");
      await captureVisual(app, `${prefix}-provider-popup.png`);
      await app.press("role:option[fixture-b]");
      await reveal(app, "label:配置值 llm_api_keys");
      await app.type("label:配置值 llm_api_keys", '["fixture-key-1","***"]');
      expect(app.texts().join(" ").includes("fixture-key-1")).toBe(false);
      await captureVisual(app, `${prefix}-masked-keys.png`);
      await app.clear("label:配置值 llm_api_keys");
      await app.type("label:配置值 llm_api_keys", '["fixture-key-1","fixture-key-2"]');
      await reveal(app, "label:发现草稿模型");
      await app.press("label:发现草稿模型");
      await app.waitFor("已发现 1 个模型；选择后仅修改草稿。");
      await reveal(app, "label:发现的模型");
      await app.press("label:发现的模型");
      await app.waitFor("role:option[fixture-discovered]");
      await captureVisual(app, `${prefix}-discovered-models.png`);
      await app.press("role:option[fixture-discovered]");
      expect(app.value("label:配置值 llm_model") === "fixture-discovered").toBe(true);
      await reveal(app, "label:配置值 llm_protocol");
      await app.press("label:配置值 llm_protocol");
      await app.press("role:option[ollama]");
      await reveal(app, "label:移除备用 fixture-a");
      await app.press("label:移除备用 fixture-a");
      await app.press("label:添加备用服务商");
      await app.press("role:option[fixture-a]");
      await app.press("label:提前备用 fixture-a");
      await reveal(app, "label:路由开关 llm.fixture-b");
      await app.press("label:路由开关 llm.fixture-b");
      await captureVisual(app, `${prefix}-fallback-gates.png`);
      await reveal(app, "label:导出系统配置");
      await captureVisual(app, `${prefix}-backup-unavailable.png`);
      expect(app.requests().filter(r => r.method === "PUT")).toHaveLength(0);
      expect(app.requests().filter(r => r.method === "POST")).toHaveLength(2);
      console.log(`CAPTURES ${prefix}`);
    });
  }
}
