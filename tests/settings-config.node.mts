import { test } from "node:test";
import { strict as assert } from "node:assert";
import { configDraftValue, configFailureMessage, configInputValue, isSensitiveConfig, redactConfigExport, schedulerOutcome, validHealthResponse } from "../src/settings-config.ts";

// Boolean-only assertions keep fixture credential values out of failure output.
test("schema secret without an item mask never prefills a credential", () => {
  assert.equal(configInputValue({ key: "provider", value: "fixture-credential" }, { key: "provider", type: "secret" }) === "", true);
  assert.equal(configInputValue({ key: "provider", value: "fixture-credential" }, { key: "provider", type: "text", secret: true }) === "", true);
});

test("sensitive names and masked values stay hidden when schema is missing", () => {
  for (const key of ["custom_token", "smtp_password", "LLM_API_KEY", "oauth_credentials"]) {
    assert.equal(isSensitiveConfig({ key, value: "fixture-credential" }), true);
    assert.equal(configInputValue({ key, value: "fixture-credential" }) === "", true);
  }
  assert.equal(configInputValue({ key: "llm_model", value: "fixture-model" }), "fixture-model");
  assert.equal(configInputValue({ key: "scheduler_enabled", value: false }), "false");
  assert.equal(configInputValue({ key: "unknown", value: "***", is_masked: true }), "");
});

test("typing a replacement whose prefix equals the original secret does not reset input", () => {
  const item = { key: "provider", value: "fixture-old" };
  const field = { key: "provider", type: "secret" };
  let value = "";
  for (const char of "fixture-old-next") {
    value = configDraftValue(item, field, value + char) ?? configInputValue(item, field);
  }
  assert.equal(value === "fixture-old-next", true);
  assert.equal(configDraftValue(item, field, ""), undefined);
});

test("configuration failures distinguish definitive rejections without exposing backend text", () => {
  const cases = [[400, "字段"], [401, "重新登录"], [403, "权限"], [409, "其他会话"], [422, "字段"], [429, "稍后"], [503, "503"]] as const;
  for (const [status, guidance] of cases) {
    const message = configFailureMessage({ status, message: "fixture-only-credential" });
    assert.equal(message.includes(guidance), true);
    assert.equal(message.includes("fixture-only-credential"), false);
    assert.equal(message.includes("结果未确认"), false);
  }
  assert.equal(configFailureMessage(new Error("fixture-only-credential")).includes("结果未确认"), true);
  assert.equal(configFailureMessage({ status: 502 }).includes("核对"), true);
});

test("export preview hides every value including unknown keys and multiline fragments", () => {
  const result = redactConfigExport("MODEL=fixture-model\nUNKNOWN=fixture-credential\nfragment-of-credential\n# fixture-credential\nexport TOKEN='fixture-credential'\n", ["model", "unknown", "token"]);
  assert.equal(result.includes("fixture-credential"), false);
  assert.equal(result.includes("fixture-model"), false);
  assert.equal(result, "MODEL=••••\nUNKNOWN=••••\n[已隐藏非配置行]\n[已隐藏非配置行]\nTOKEN=••••");
});

test("multiline secret continuations that resemble env assignments never become visible keys", () => {
  const result = redactConfigExport("TOKEN=first-line\nfixtureCredentialFragment=last-line", ["token"]);
  assert.equal(result.includes("fixtureCredentialFragment"), false);
  assert.equal(result.includes("first-line"), false);
  assert.equal(result.includes("last-line"), false);
});

test("scheduler success requires accepted without business error and distinguishes running", () => {
  assert.equal(schedulerOutcome({ accepted: false }).kind, "error");
  assert.equal(schedulerOutcome({ accepted: true, error: "fixture failure" }).kind, "error");
  assert.equal(schedulerOutcome({ accepted: true, running: true }).kind, "accepted");
  assert.equal(schedulerOutcome({ accepted: true, running: false, finished_at: "2027-01-01" }).kind, "completed");
  assert.equal(schedulerOutcome({ accepted: true }).kind, "accepted");
  assert.equal(schedulerOutcome({}).kind, "error");
});

test("HTTP 200 is not sufficient evidence of a healthy dsa server", () => {
  for (const body of [null, {}, [], { version: "fixture" }, { status: "error" }, "html"]) {
    assert.equal(validHealthResponse(body), false);
  }
  assert.equal(validHealthResponse({ status: "ok", version: "fixture" }), true);
});
