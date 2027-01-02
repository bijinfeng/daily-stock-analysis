import { open, type StubResponse } from "nsh/test";
import { SERVER_BASE_KEY } from "./src/server-config";

export const API = "http://127.0.0.1:8000";
export const SHOTS = "screenshots/fixes-2027-01-01/settings";
export const fields = [
  { key: "scheduler_enabled", type: "boolean", default: false, description: "Enable the in-process scheduler" },
  { key: "scheduler_interval_minutes", type: "number", default: 60 },
  { key: "llm_model", type: "string", required: true, description: "Default generation model" },
  { key: "llm_api_key", type: "secret", secret: true },
  { key: "fixture_enum", type: "enum" },
];
export const items = [
  { key: "scheduler_enabled", value: false },
  { key: "scheduler_interval_minutes", value: 60 },
  { key: "llm_model", value: "fixture-model" },
  { key: "llm_api_key", value: "***", is_masked: true, raw_value_exists: true },
  { key: "fixture_enum", value: "existing" },
];
export async function start(section = "系统配置", overrides: Record<string, StubResponse | ((request: { body: string }) => StubResponse | Promise<StubResponse>)> = {}, colorScheme: "light" | "dark" = "light", viewport = { width: 1280, height: 1000 }) {
  const auth = { authEnabled: false, loggedIn: false, passwordSet: false, passwordChangeable: false, setupState: "disabled" };
  const app = await open("./App.tsx", {
    platform: "macos", ...viewport, colorScheme,
    storage: { [SERVER_BASE_KEY]: API, "dsa.appearance.v1": colorScheme },
    network: {
      [`GET ${API}/api/v1/auth/status`]: { body: auth },
      [`GET ${API}/api/auth/status`]: { body: auth },
      [`GET ${API}/api/health`]: { body: { status: "ok", version: "fixture", timestamp: "2027-01-01T00:00:00Z" } },
      [`GET ${API}/api/v1/plugins`]: { body: { statuses: [], startup_order: [] } },
      [`GET ${API}/api/v1/history?limit=5`]: { body: { items: [], total: 0, page: 1, limit: 5 } },
      [`GET ${API}/api/v1/stocks/watchlist`]: { body: { stock_codes: [] } },
      [`GET ${API}/api/v1/alerts/rules?page_size=100`]: { body: { items: [], total: 0, page: 1, page_size: 100 } },
      [`GET ${API}/api/v1/analysis/tasks?limit=20`]: { body: { items: [], total: 0 } },
      [`GET ${API}/api/v1/system/config`]: { body: { config_version: "fixture-v1", items } },
      [`GET ${API}/api/v1/system/config/schema`]: { body: { version: "fixture-v1", fields } },
      [`GET ${API}/api/v1/system/config/legacy-import/scan?path=fixture-only`]: { body: { source_path: "fixture-only", exists: true, items: [{ kind: "env", found: true, path: "fixture-only", summary: "fixture" }] } },
      [`POST ${API}/api/v1/system/config/legacy-import/validate`]: { body: { valid: true, issues: [], will_import: { env_keys: 2, database_tables: 1, strategies: 0, oauth: 0 } } },
      ...overrides,
    },
  });
  if (viewport.width < 1024) await app.press("label:打开导航");
  await app.press("label:系统设置");
  if (viewport.width < 1100) {
    await app.press("label:设置分组");
    await app.press(`role:option[${section}]`);
  } else await app.press(`role:tab[${section}]`);
  return app;
}
