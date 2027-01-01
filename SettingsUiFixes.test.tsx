import { expect, test, type App } from "nsh/test";
import { API, SHOTS, start } from "./SettingsUiFixes.support";
import { captureVisual } from "./VisualTestCapture";

async function capture(app: App, name: string) {
  return captureVisual(app, `${SHOTS}/${name}.png`);
}

// Only counts and sanitized assertions reach failure output, never request bodies.
test("schema controls serialize typed edits and preserve untouched masked values", async () => {
  let validPayload = false;
  const app = await start("系统配置", {
    [`PUT ${API}/api/v1/system/config`]: (request: { body: string }) => {
      const body = JSON.parse(request.body);
      validPayload = body.config_version === "fixture-v1" && body.items.length === 2 &&
        body.items.some((item: { key: string; value: unknown }) => item.key === "scheduler_enabled" && item.value === true) &&
        body.items.some((item: { key: string; value: unknown }) => item.key === "scheduler_interval_minutes" && item.value === 75);
      return { body: { config_version: "fixture-v2", updated_count: 2, reloaded: true } };
    },
  });
  await app.waitFor("role:switch");
  expect(app.shows("role:spinbutton")).toBe(true);
  // enum values are not part of this backend's contract; do not invent choices.
  expect(app.shows("label:配置值 fixture_enum")).toBe(true);
  expect(app.value("label:配置值 llm_api_key") === "").toBe(true);
  await app.type("label:配置值 llm_api_key", "***");
  await app.press("label:配置值 scheduler_enabled");
  await app.clear("label:配置值 scheduler_interval_minutes");
  await app.type("label:配置值 scheduler_interval_minutes", "75");
  await app.press("label:保存系统配置");
  await app.waitFor("已保存 2 项配置。服务商及通知等配置可能需要重启服务端后生效。");
  expect(validPayload).toBe(true);
});

test("secret replacement and string edits serialize without submitting masks", async () => {
  let validPayload = false;
  const app = await start("系统配置", {
    [`PUT ${API}/api/v1/system/config`]: (request: { body: string }) => {
      const body = JSON.parse(request.body);
      validPayload = body.items.length === 2 &&
        body.items.some((item: { key: string; value: unknown }) => item.key === "llm_model" && item.value === "fixture-next") &&
        body.items.some((item: { key: string; value: unknown }) => item.key === "llm_api_key" && item.value === "fixture-only-replacement");
      return { body: { config_version: "fixture-v2", updated_count: 2, reloaded: true } };
    },
  });
  await app.waitFor("label:配置值 llm_model");
  await app.clear("label:配置值 llm_model");
  await app.type("label:配置值 llm_model", "fixture-next");
  await app.type("label:配置值 llm_api_key", "fixture-only-replacement");
  // Boolean assertions only: do not put sensitive input into assertion output.
  expect(app.texts().join(" ").includes("fixture-only-replacement")).toBe(false);
  await app.press("label:保存系统配置");
  await app.waitFor("已保存 2 项配置。服务商及通知等配置可能需要重启服务端后生效。");
  expect(validPayload).toBe(true);
});

test("server validation issues appear next to the affected control", async () => {
  const app = await start("系统配置", {
    [`POST ${API}/api/v1/system/config/validate`]: { body: { valid: false, issues: [{ key: "llm_model", message: "fixture字段错误" }] } },
  });
  await app.waitFor("label:配置值 llm_model");
  await app.type("label:配置值 llm_model", "-edit");
  await app.press("label:校验系统配置");
  await app.waitFor("fixture字段错误");
  const control = app.layout("label:配置值 llm_model");
  const issue = app.layout("fixture字段错误");
  expect(control).not.toBeNull();
  expect(issue).not.toBeNull();
  expect((issue?.y ?? Infinity) - (control?.y ?? 0)).toBeLessThan(80);
});

test("clearing a number never silently serializes it as zero", async () => {
  let writes = 0;
  const app = await start("系统配置", {
    [`PUT ${API}/api/v1/system/config`]: () => {
      writes++;
      return { body: { config_version: "fixture-v2", updated_count: 1, reloaded: true } };
    },
  });
  await app.waitFor("role:spinbutton");
  await app.clear("label:配置值 scheduler_interval_minutes");
  await app.press("label:保存系统配置");
  await app.waitFor("请输入有效数字");
  expect(writes).toBe(0);
});

test("required validation stays by its control without mutation", async () => {
  const app = await start();
  await app.waitFor("label:配置值 llm_model");
  await app.clear("label:配置值 llm_model");
  await app.press("label:保存系统配置");
  await app.waitFor("此项为必填项");
  expect(app.requests().filter((r) => r.method !== "GET")).toHaveLength(0);
});

test("config import conflict keeps input and allows explicit retry", async () => {
  let calls = 0;
  const app = await start("系统配置", {
    [`POST ${API}/api/v1/system/config/import`]: () => {
      calls++;
      return { status: 409, body: { error: "config_conflict" } };
    },
  });
  await app.waitFor("label:配置值 llm_model");
  await app.scroll("llm_model", 650);
  await app.type("label:导入配置内容", "llm_model=fixture-next");
  await app.press("label:导入系统配置");
  expect(calls).toBe(0);
  await app.press("label:最终确认配置导入");
  await app.waitFor("配置已被其他会话修改，请刷新后重试");
  expect(calls).toBe(1);
  expect(app.value("label:导入配置内容") === "llm_model=fixture-next").toBe(true);
  await app.press("label:导入系统配置");
  await app.waitFor("role:alertdialog");
  await app.press("label:取消配置导入");
  expect(calls).toBe(1);
});

for (const color of ["light", "dark"] as const) {
  test(`config import preview cancel and final confirmation ${color}`, async () => {
    let calls = 0;
    let validPayload = false;
    const content = "# fixture\nexport SCHEDULER_ENABLED=true\nllm_model='fixture=next'\nllm_model=last";
    const app = await start("系统配置", {
      [`POST ${API}/api/v1/system/config/import`]: (request: { body: string }) => {
        calls++;
        const body = JSON.parse(request.body);
        validPayload = body.content.replace(/\r\n|\r/g, "\n") === content && body.config_version === "fixture-v1";
        return { body: { config_version: "fixture-v2", imported_count: 2, reloaded: true } };
      },
    }, color);
    await app.waitFor("role:switch");
    await capture(app, `schema-${color}`);
    await app.scroll("llm_model", 650);
    await app.type("label:导入配置内容", content);
    expect(app.value("label:导入配置内容")?.replace(/\r\n|\r/g, "\n") === content).toBe(true);
    await app.press("label:导入系统配置");
    await app.waitFor("role:alertdialog");
    expect(calls).toBe(0);
    expect(app.texts().join(" ")).toContain("覆盖 2 项");
    expect(app.texts().join(" ")).toContain("高影响");
    await capture(app, `config-confirm-${color}`);
    await app.press("label:取消配置导入");
    expect(calls).toBe(0);
    await app.press("label:导入系统配置");
    await app.press("label:最终确认配置导入");
    await app.waitFor("已导入 2 项配置");
    expect(calls).toBe(1);
    expect(validPayload).toBe(true);
  });

  test(`legacy import final confirmation cancel and apply ${color}`, async () => {
    let calls = 0;
    let validPayload = false;
    const app = await start("旧数据导入", {
      [`POST ${API}/api/v1/system/config/legacy-import/apply`]: (request: { body: string }) => {
        calls++;
        const body = JSON.parse(request.body);
        validPayload = body.path === "fixture-only" && body.confirm === true;
        return { body: { imported: { env_keys: 2 }, skipped: ["strategies", "oauth"], backup_path: "fixture-backup" } };
      },
    }, color);
    await app.type("label:旧版工作区路径", "fixture-only");
    await app.press("label:扫描旧数据");
    await app.waitFor("扫描结果");
    await app.press("label:校验旧数据导入");
    await app.waitFor("可以导入");
    await app.press("label:确认导入旧数据");
    await app.waitFor("role:alertdialog");
    expect(calls).toBe(0);
    expect(app.texts().join(" ")).toContain("备份");
    expect(app.texts().join(" ")).toContain("跳过");
    await capture(app, `legacy-confirm-${color}`);
    await app.press("label:取消旧数据导入");
    expect(calls).toBe(0);
    await app.press("label:确认导入旧数据");
    await app.press("label:最终确认旧数据导入");
    await app.waitFor("旧数据导入完成");
    expect(calls).toBe(1);
    expect(validPayload).toBe(true);
  });
}
