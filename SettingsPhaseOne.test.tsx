import { expect, test } from "nsh/test";
import { API, fields, items, start } from "./SettingsUiFixes.support";

test("schema-only secret metadata keeps the original value out of the control", async () => {
  const app = await start("系统配置", {
    [`GET ${API}/api/v1/system/config`]: { body: { config_version: "fixture-v1", items: items.map((item) => item.key === "llm_api_key" ? { key: item.key, value: "fixture-only-credential", raw_value_exists: true } : item) } },
  });
  await app.waitFor("label:配置值 llm_api_key");
  expect(app.value("label:配置值 llm_api_key") === "").toBe(true);
  expect(app.texts().join(" ").includes("fixture-only-credential")).toBe(false);
});

test("a replacement secret sharing the saved prefix is submitted intact", async () => {
  let intact = false;
  const app = await start("系统配置", {
    [`GET ${API}/api/v1/system/config`]: { body: { config_version: "fixture-v1", items: items.map((item) => item.key === "llm_api_key" ? { key: item.key, value: "fixture-old", raw_value_exists: true } : item) } },
    [`PUT ${API}/api/v1/system/config`]: (request: { body: string }) => {
      const body = JSON.parse(request.body);
      intact = body.items.length === 1 && body.items[0].value === "fixture-old-next";
      return { body: { config_version: "fixture-v2", updated_count: 1, reloaded: true } };
    },
  });
  await app.waitFor("label:配置值 llm_api_key");
  // Focus once: selector-driven type() can refocus the native secure editor
  // and replace its selection. Keyboard input preserves real incremental edits.
  await app.type("label:配置值 llm_api_key", "");
  let prefix = "";
  for (const char of "fixture-old-next") {
    prefix += char;
    await app.keyboard.press(char);
    // Compare only booleans so a failure never prints credential contents.
    expect(app.value("label:配置值 llm_api_key") === prefix).toBe(true);
  }
  await app.press("label:保存系统配置");
  await app.waitFor("已保存 1 项配置。服务商及通知等配置可能需要重启服务端后生效。");
  expect(intact).toBe(true);
});

test("expired configuration sessions get login recovery without exposing backend text", async () => {
  const app = await start("系统配置", {
    [`PUT ${API}/api/v1/system/config`]: { status: 401, body: { message: "fixture-only-credential" } },
  });
  await app.waitFor("label:配置值 llm_model");
  await app.type("label:配置值 llm_model", "-next");
  await app.press("label:保存系统配置");
  await app.waitFor("label:重新登录以恢复配置操作");
  expect(app.texts().join(" ").includes("fixture-only-credential")).toBe(false);
});

test("export renders a redacted preview instead of raw credentials", async () => {
  const app = await start("系统配置", {
    [`GET ${API}/api/v1/system/config/export`]: { body: { config_version: "fixture-v1", exported_at: "2027-01-01", content: "UNKNOWN=fixture-only-credential\nLLM_MODEL=fixture-model" } },
  });
  await app.waitFor("label:配置值 llm_model");
  await app.scroll("llm_model", 650);
  await app.press("label:导出系统配置");
  await app.waitFor("导出预览（所有值已隐藏，不能用作备份）");
  expect(app.texts().join(" ").includes("fixture-only-credential")).toBe(false);
});

test("importing a secret mask never overwrites the saved credential", async () => {
  const app = await start("系统配置");
  await app.waitFor("label:配置值 llm_model");
  await app.scroll("llm_model", 650);
  await app.type("label:导入配置内容", "LLM_API_KEY=***");
  await app.press("label:导入系统配置");
  await app.waitFor("敏感配置包含掩码，不能作为真实凭据导入");
  expect(app.shows("role:alertdialog")).toBe(false);
  expect(app.requests().filter((request) => request.method === "POST")).toHaveLength(0);
});

test("schema errors are visible and can be retried without untyped writes", async () => {
  let loads = 0;
  const app = await start("系统配置", {
    [`GET ${API}/api/v1/system/config/schema`]: () => ++loads === 1
      ? { status: 503, body: { error: "service_unavailable" } }
      : { body: { version: "fixture-v1", fields } },
  });
  await app.waitFor("配置字段定义不可用 · 暂不可用");
  await app.press("label:重试");
  await app.waitFor("role:switch");
  expect(loads).toBe(2);
});

test("legacy confirmation discloses scope and keeps confirmation reachable at minimum height", async () => {
  const app = await start("旧数据导入", {}, "light", { width: 1280, height: 640 });
  await app.type("label:旧版工作区路径", "fixture-only");
  await app.press("label:扫描旧数据");
  await app.waitFor("扫描结果");
  await app.press("label:校验旧数据导入");
  await app.waitFor("可以导入");
  await app.press("label:确认导入旧数据");
  await app.waitFor("role:alertdialog");
  expect(app.texts().join(" ")).toContain("跨类型导入不是统一事务");
  expect(app.texts().join(" ")).toContain("策略与登录凭据");
  expect(app.layout("label:最终确认旧数据导入")?.clipped).toBe(false);
  await app.press("label:取消旧数据导入");
  expect(app.requests().filter((request) => request.url.includes("legacy-import/apply"))).toHaveLength(0);
});

test("notification 503 requires an explicit retry and distinguishes delivery", async () => {
  let calls = 0;
  const app = await start("通知渠道", {
    [`GET ${API}/api/v1/notify/channels`]: { body: { channels: [{ id: "wecom", configured: true }] } },
    [`POST ${API}/api/v1/notify/test`]: () => ++calls === 1
      ? { status: 503, body: { error: "service_unavailable" } }
      : { body: { delivered: true, suppressed: null, attempts: [{ channel: "wecom", success: true }] } },
  });
  await app.waitFor("label:发送测试 企业微信机器人");
  await app.press("label:发送测试 企业微信机器人");
  await app.waitFor("企业微信机器人 · 通知服务暂不可用，请稍后重试");
  expect(calls).toBe(1);
  await app.press("label:重新发送测试通知");
  await app.waitFor("企业微信机器人 · 测试通知已被渠道接受（不代表收件人已收到）");
  expect(calls).toBe(2);
});

test("a 200 health response without status is not connection success", async () => {
  const target = "http://127.0.0.1:18001";
  const app = await start("服务器连接", {
    [`GET ${target}/api/health`]: { body: { version: "fixture" } },
  });
  await app.clear("label:服务端地址");
  await app.type("label:服务端地址", target);
  await app.press("label:测试连接");
  await app.waitFor("连接失败");
  expect(app.texts().join(" ")).toContain("不能确认服务正常");
  expect(app.shows("连接成功")).toBe(false);
});

test("scheduler business failure is not a successful analysis", async () => {
  const app = await start("系统运维", {
    [`GET ${API}/api/v1/system/doctor`]: { body: { generated_at: "2027-01-01", ok: true, checks: [] } },
    [`GET ${API}/api/v1/system/scheduler/status`]: { body: { enabled: true, running: false } },
    [`POST ${API}/api/v1/system/scheduler/run-now`]: { body: { accepted: true, running: false, error: "fixture failure" } },
  });
  await app.waitFor("label:立即运行一次");
  await app.press("label:立即运行一次");
  await app.waitFor("调度执行失败");
  expect(app.texts().join(" ").includes("已触发定时分析")).toBe(false);
  expect(app.texts().join(" ").includes("调度已执行")).toBe(false);
});

test("changing sections returns long settings content to the top", async () => {
  const app = await start("系统运维", {
    [`GET ${API}/api/v1/system/doctor`]: { body: { generated_at: "2027-01-01", ok: true, checks: [] } },
    [`GET ${API}/api/v1/system/scheduler/status`]: { body: { enabled: false, running: false } },
  });
  await app.waitFor("系统诊断");
  const baseline = app.layout("系统诊断");
  await app.press("role:tab[系统配置]");
  await app.waitFor("label:配置值 llm_model");
  const before = app.layout("llm_model");
  await app.scroll("llm_model", 650);
  expect(app.layout("llm_model")?.y).toBeLessThan(before?.y ?? -Infinity);
  await app.type("label:全局搜索", "系统运维");
  await app.submit("label:全局搜索");
  await app.waitFor("系统诊断");
  expect(app.layout("系统诊断")?.y).toBe(baseline?.y);
  expect(app.layout("系统诊断")?.clipped).toBe(false);
});
