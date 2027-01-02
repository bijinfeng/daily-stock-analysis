import { expect, test } from "nsh/test";
import { API, start } from "./SettingsUiFixes.support";
import { mixedEffective, phaseConfig, phaseItems, startPhaseTwo } from "./SettingsPhaseTwo.support";
import { responseGate } from "./MarketFreshness.support";

// Real settings controls with fixture-only HTTP boundaries. Never print credentials or bodies.
test("saved evidence distinguishes applied deferred supported failure and unsupported without restart promises", async () => {
  const app = await startPhaseTwo();
  await app.waitFor("部分生效");
  expect(app.shows("label:llm_model · 已生效")).toBe(true);
  expect(app.shows("label:llm_base_url · 待重启")).toBe(true);
  expect(app.shows("label:llm_enabled · 应用失败")).toBe(true);
  expect(app.shows("label:plugin_enabled · 不支持")).toBe(true);
  expect(app.shows("Fixture consumer unsupported")).toBe(true);
  expect(app.texts().join(" ")).toContain("不支持的配置不能通过重启生效。");
});

test("save uses operation evidence instead of treating persistence or stale GET as complete application", async () => {
  let valid = false;
  const app = await startPhaseTwo({
    [`PUT ${API}/api/v1/system/config`]: ({ body }) => {
      const input = JSON.parse(body);
      valid = input.reload_now === true && input.items.length === 1 && input.items[0].value === "fixture-next";
      return { body: { config_version: "fixture-v2", updated_count: 1, reloaded: false, restart_required: false, effective: { reloaded: false, partially_applied: false, restart_required: false, fields: [{ key: "llm_model", status: "failed", supported: true, reason: "Fixture previous runtime retained" }] } } };
    },
  });
  await app.waitFor("label:配置值 llm_model");
  await app.clear("label:配置值 llm_model");
  await app.type("label:配置值 llm_model", "fixture-next");
  await app.press("label:保存系统配置");
  await app.waitFor("Fixture previous runtime retained");
  expect(app.shows("label:llm_model · 应用失败")).toBe(true);
  expect(app.shows("label:llm_model · 已生效")).toBe(false);
  expect(valid).toBe(true);
});

test("older servers without effective evidence never infer application from reloaded", async () => {
  const app = await start("系统配置", {
    [`PUT ${API}/api/v1/system/config`]: { body: { updated_count: 1, reloaded: true, config_version: "fixture-v2" } },
  });
  await app.waitFor("label:配置值 llm_model");
  await app.type("label:配置值 llm_model", "-next");
  await app.press("label:保存系统配置");
  await app.waitFor("已保存 1 项配置。运行时生效状态未确认。");
  expect(app.shows("全部生效")).toBe(false);
});

test("provider protocol and plugin routing gates only offer schema supplied enum choices", async () => {
  let valid = false;
  const app = await startPhaseTwo({
    [`PUT ${API}/api/v1/system/config`]: ({ body }) => {
      const input = JSON.parse(body);
      valid = input.items.some((i: {key: string; value: unknown}) => i.key === "llm_provider" && i.value === "fixture-b") &&
        input.items.some((i: {key: string; value: unknown}) => i.key === "llm_protocol" && i.value === "ollama") &&
        input.items.some((i: {key: string; value: Record<string, boolean>}) => i.key === "plugin_enabled" && i.value["llm.fixture-b"] === true && i.value["llm.fixture-a"] === true);
      return { body: { updated_count: input.items.length, effective: mixedEffective } };
    },
  });
  await app.waitFor("label:配置值 llm_provider");
  await app.press("label:配置值 llm_provider");
  expect(app.shows("role:option[fixture-b]")).toBe(true);
  expect(app.shows("role:option[unknown]")).toBe(false);
  await app.press("role:option[fixture-b]");
  await app.press("label:配置值 llm_protocol");
  await app.press("role:option[ollama]");
  await app.press("label:路由开关 llm.fixture-b");
  expect(app.shows("label:路由开关 market.fixture")).toBe(false);
  await app.press("label:保存系统配置");
  expect(valid).toBe(true);
});

test("fallback priority reorders and removes provider ids as a typed array", async () => {
  let valid = false;
  const app = await startPhaseTwo({
    [`PUT ${API}/api/v1/system/config`]: ({ body }) => {
      const input = JSON.parse(body);
      valid = input.items.length === 1 && input.items[0].key === "llm_fallback_providers" && JSON.stringify(input.items[0].value) === '["fixture-a"]';
      return { body: { updated_count: 1, effective: mixedEffective } };
    },
  });
  await app.waitFor("label:提前备用 fixture-a");
  await app.press("label:提前备用 fixture-a");
  await app.press("label:移除备用 fixture-b");
  await app.press("label:保存系统配置");
  expect(valid).toBe(true);
});

test("structured secrets remain hidden preserve untouched and explicitly clear or replace typed JSON", async () => {
  let valid = false;
  const app = await startPhaseTwo({
    [`PUT ${API}/api/v1/system/config`]: ({ body }) => {
      const input = JSON.parse(body);
      valid = input.items.length === 2 && input.items.some((i: {key: string; value: unknown}) => i.key === "llm_api_keys" && JSON.stringify(i.value) === '["fixture-key-1","***"]') &&
        input.items.some((i: {key: string; value: unknown}) => i.key === "llm_extra_headers" && JSON.stringify(i.value) === '{}');
      return { body: { updated_count: 2, effective: mixedEffective } };
    },
  });
  await app.waitFor("label:配置值 llm_api_keys");
  expect(app.value("label:配置值 llm_api_keys") === "").toBe(true);
  expect(app.value("label:配置值 llm_extra_headers") === "").toBe(true);
  await app.type("label:配置值 llm_api_keys", '["fixture-key-1","***"]');
  await app.press("label:清空敏感值 llm_extra_headers");
  expect(app.texts().join(" ").includes("fixture-key-1")).toBe(false);
  await app.press("label:保存系统配置");
  expect(valid).toBe(true);
});

test("invalid structured credentials are rejected locally without sending a write", async () => {
  const app = await startPhaseTwo();
  await app.waitFor("label:配置值 llm_api_keys");
  await app.type("label:配置值 llm_api_keys", '{"bad":"fixture"}');
  await app.press("label:保存系统配置");
  await app.waitFor("请输入字符串数组 JSON");
  expect(app.requests().filter(r => r.method === "PUT")).toHaveLength(0);
});

test("discovery requires explicit credentials and forwards multi keys headers without a model then offers selection", async () => {
  let valid = false;
  const app = await startPhaseTwo({
    [`POST ${API}/api/v1/system/config/llm/discover-models`]: ({ body }) => {
      const input = JSON.parse(body);
      valid = input.protocol === "openai" && input.model === undefined && input.models === undefined && input.api_key === undefined &&
        JSON.stringify(input.api_keys) === '["fixture-key-1","fixture-key-2"]' && input.extra_headers["X-Fixture"] === "fixture-header";
      return { body: { success: true, models: ["fixture-discovered"], source: "remote", error_code: null } };
    },
  });
  await app.waitFor("label:发现草稿模型");
  await app.press("label:发现草稿模型");
  await app.waitFor("模型发现需要显式草稿凭据；不会读取已保存的密钥。");
  expect(app.requests().filter(r => r.method === "POST")).toHaveLength(0);
  await app.clear("label:配置值 llm_model");
  await app.type("label:配置值 llm_api_keys", '["fixture-key-1","fixture-key-2"]');
  await app.type("label:配置值 llm_extra_headers", '{"X-Fixture":"fixture-header"}');
  await app.press("label:发现草稿模型");
  await app.waitFor("已发现 1 个模型；选择后仅修改草稿。");
  await app.press("label:发现的模型");
  await app.press("role:option[fixture-discovered]");
  expect(app.value("label:配置值 llm_model") === "fixture-discovered").toBe(true);
  expect(valid).toBe(true);
  expect(app.requests().filter(r => r.method === "PUT")).toHaveLength(0);
});

test("discovery requires an explicit protocol instead of guessing when saved protocol is absent", async () => {
  const app = await startPhaseTwo({
    [`GET ${API}/api/v1/system/config`]: { body: { ...phaseConfig, items: phaseItems.filter(item => item.key !== "llm_protocol") } },
    [`POST ${API}/api/v1/system/config/llm/discover-models`]: { body: { success: true, models: ["fixture-discovered"], source: "remote" } },
  });
  await app.waitFor("label:配置值 llm_api_keys");
  await app.type("label:配置值 llm_api_keys", '["fixture-key-1"]');
  await app.press("label:发现草稿模型");
  await app.waitFor("请先显式选择协议后再发现模型；不会猜测默认协议。");
  expect(app.requests().filter(r => r.method === "POST")).toHaveLength(0);
});

test("a pending save disables discovered-model selection so no unsent model edit is lost", async () => {
  const gate = responseGate({ body: { config_version: "fixture-v2", updated_count: 1, effective: mixedEffective } });
  try {
    const app = await startPhaseTwo({
      [`PUT ${API}/api/v1/system/config`]: () => gate.response,
      [`POST ${API}/api/v1/system/config/llm/discover-models`]: { body: { success: true, models: ["fixture-discovered"], source: "remote" } },
    });
    await app.waitFor("label:配置值 llm_api_keys");
    await app.type("label:配置值 llm_api_keys", '["fixture-key-1"]');
    await app.press("label:发现草稿模型");
    await app.waitFor("已发现 1 个模型；选择后仅修改草稿。");
    await app.press("label:保存系统配置");
    await app.waitUntil(() => app.requests().some(r => r.method === "PUT"));
    let disabled = false;
    try { await app.press("label:发现的模型"); }
    catch (error) { disabled = String(error).includes("is disabled"); }
    expect(disabled).toBe(true);
    expect(app.shows("role:option[fixture-discovered]")).toBe(false);
    gate.release();
    await app.waitUntil(() => app.requests().filter(r => r.method === "GET" && r.url.includes("/system/config")).length >= 2);
    expect(app.value("label:配置值 llm_model") === "fixture-model").toBe(true);
  } finally { gate.release(); }
});

test("draft smoke sends pending typed items only and unsupported is not success or saved application", async () => {
  let valid = false;
  const app = await startPhaseTwo({
    [`POST ${API}/api/v1/system/config/generation-backends/smoke-test`]: ({ body }) => {
      const input = JSON.parse(body);
      valid = input.items.length === 1 && input.items[0].key === "llm_model" && input.items[0].value === "fixture-next" && input.mode === "chat";
      return { body: { success: false, supported: false, error_code: "unsupported", message: "fixture-only-diagnostic" } };
    },
  });
  await app.waitFor("label:配置值 llm_model");
  await app.clear("label:配置值 llm_model");
  await app.type("label:配置值 llm_model", "fixture-next");
  await app.press("label:测试临时草稿");
  await app.waitFor("草稿测试不支持（unsupported），未保存或应用。");
  expect(app.value("label:配置值 llm_model") === "fixture-next").toBe(true);
  expect(app.texts().join(" ").includes("fixture-only-diagnostic")).toBe(false);
  expect(app.shows("label:llm_model · 已生效")).toBe(true);
  expect(app.requests().filter(r => r.method === "PUT")).toHaveLength(0);
  expect(valid).toBe(true);
});

test("trimmed credential masks never leave the discovery UI", async () => {
  const app = await startPhaseTwo();
  await app.waitFor("label:配置值 llm_api_key");
  await app.type("label:配置值 llm_api_key", " *** ");
  await app.press("label:发现草稿模型");
  await app.waitFor("模型发现需要显式草稿凭据；不会读取已保存的密钥。");
  expect(app.requests().filter(r => r.method === "POST")).toHaveLength(0);
});

test("probe failures show real stable retry codes with explicit retry and no provider diagnostic text", async () => {
  let calls = 0;
  const app = await startPhaseTwo({
    [`POST ${API}/api/v1/system/config/generation-backends/smoke-test`]: () => ++calls === 1
      ? { body: { success: false, error_code: "rate_limited", retryable: true, message: "fixture-private-diagnostic" } }
      : { body: { success: true, resolved_model: "fixture-model" } },
  });
  await app.waitFor("label:测试临时草稿");
  await app.press("label:测试临时草稿");
  await app.waitFor("草稿测试失败（rate_limited），可手动重试；未保存或应用。");
  expect(calls).toBe(1);
  expect(app.texts().join(" ").includes("fixture-private-diagnostic")).toBe(false);
  await app.press("label:测试临时草稿");
  await app.waitFor("草稿测试通过，仅验证 chat；未保存或应用。vision / tools 未测试。");
  expect(calls).toBe(2);
  expect(app.requests().filter(r => r.method === "PUT")).toHaveLength(0);
});

test("raw backup remains unavailable without independent authorization even with authentication disabled", async () => {
  const app = await startPhaseTwo();
  await app.waitFor("原始备份不可用：缺少独立桌面授权。");
  expect(app.shows("label:导出原始配置")).toBe(false);
  expect(app.shows("label:导入原始配置")).toBe(false);
  expect(app.requests().some(r => r.url.includes("raw=true"))).toBe(false);
});

test("import displays operation effective evidence and never sends raw authorization", async () => {
  let valid = false;
  const app = await start("系统配置", {
    [`POST ${API}/api/v1/system/config/import`]: ({ body }) => {
      const input = JSON.parse(body);
      valid = input.raw === undefined && input.reload_now === true;
      return { body: { imported_count: 1, effective: { reloaded: false, partially_applied: false, restart_required: false, fields: [{ key: "llm_model", status: "failed", supported: false, reason: "Fixture import unsupported" }] } } };
    },
  });
  await app.waitFor("label:导入配置内容");
  await app.type("label:导入配置内容", "llm_model=fixture-next");
  await app.press("label:导入系统配置");
  await app.press("label:最终确认配置导入");
  await app.waitFor("Fixture import unsupported");
  expect(app.shows("label:llm_model · 不支持")).toBe(true);
  expect(valid).toBe(true);
});

test("destination binding rejection keeps the draft and provides a safe credential reset recovery", async () => {
  const app = await startPhaseTwo({
    [`PUT ${API}/api/v1/system/config`]: { status: 400, body: { error: "saved_secret_destination_changed", message: "fixture-only-diagnostic" } },
  });
  await app.waitFor("label:配置值 llm_base_url");
  await app.clear("label:配置值 llm_base_url");
  await app.type("label:配置值 llm_base_url", "http://127.0.0.1:18100/v1");
  await app.press("label:保存系统配置");
  await app.waitFor("目标已改变：请清空或替换旧密钥、密钥数组及认证请求头后重试。");
  expect(app.value("label:配置值 llm_base_url") === "http://127.0.0.1:18100/v1").toBe(true);
  expect(app.texts().join(" ").includes("fixture-only-diagnostic")).toBe(false);
});
