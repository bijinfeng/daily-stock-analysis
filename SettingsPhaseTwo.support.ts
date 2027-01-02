import type { StubResponse } from "nsh/test";
import { API, start } from "./SettingsUiFixes.support";

export const phaseFields = [
  { key: "llm_provider", type: "string", enum: ["fixture-a", "fixture-b"] },
  { key: "llm_protocol", type: "string", enum: ["openai", "anthropic", "gemini", "ollama", "azure"] },
  { key: "llm_model", type: "string" },
  { key: "llm_base_url", type: "string" },
  { key: "llm_enabled", type: "boolean", default: true },
  { key: "llm_api_key", type: "secret", secret: true },
  { key: "llm_api_keys", type: "array", secret: true, default: [], items: { type: "string" } },
  { key: "llm_extra_headers", type: "object", secret: true, default: {} },
  { key: "llm_fallback_providers", type: "array", default: [], items: { type: "string", enum: ["fixture-a", "fixture-b"] } },
  { key: "plugin_enabled", type: "object", default: {}, allowed_keys: ["llm.fixture-a", "llm.fixture-b"] },
];
export const phaseItems = [
  { key: "llm_provider", value: "fixture-a" },
  { key: "llm_protocol", value: "openai" },
  { key: "llm_model", value: "fixture-model" },
  { key: "llm_base_url", value: "http://127.0.0.1:18099/v1" },
  { key: "llm_enabled", value: true },
  { key: "llm_api_key", value: "***", is_masked: true, raw_value_exists: true },
  { key: "llm_api_keys", value: ["***", "***"], is_masked: true, raw_value_exists: true },
  { key: "llm_extra_headers", value: { "X-Fixture": "***" }, is_masked: true, raw_value_exists: true },
  { key: "llm_fallback_providers", value: ["fixture-b", "fixture-a"] },
  { key: "plugin_enabled", value: { "llm.fixture-a": true, "llm.fixture-b": false } },
];
export const mixedEffective = {
  reloaded: false, partially_applied: true, restart_required: true,
  fields: [
    { key: "llm_model", status: "applied", supported: true, reason: "Fixture registry consumed model" },
    { key: "llm_base_url", status: "restart_required", supported: true, reason: "Fixture reload deferred" },
    { key: "llm_enabled", status: "failed", supported: true, reason: "Fixture build failed; previous registry retained" },
    { key: "plugin_enabled", status: "failed", supported: false, reason: "Fixture consumer unsupported" },
  ],
};
export const phaseConfig = {
  config_version: "fixture-v1", items: phaseItems, effective: mixedEffective,
  capabilities: { raw_backup: false, raw_backup_reason: "Independent desktop authorization is unavailable" },
};
export function startPhaseTwo(overrides: Record<string, StubResponse | ((request: { body: string }) => StubResponse | Promise<StubResponse>)> = {}, color: "light" | "dark" = "light", viewport = { width: 1280, height: 820 }) {
  return start("系统配置", {
    [`GET ${API}/api/v1/system/config`]: { body: phaseConfig },
    [`GET ${API}/api/v1/system/config/schema`]: { body: { version: "fixture-v1", fields: phaseFields } },
    ...overrides,
  }, color, viewport);
}
