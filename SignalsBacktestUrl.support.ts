import { open, type OpenOptions } from "nsh/test";
import { routes } from "./PortfolioSignalUiFixes.support";
import { SERVER_BASE_KEY } from "./src/server-config";
export const API = "http://127.0.0.1:8000";
const signalPage = routes[`GET ${API}/api/v1/decision-signals?page=1&page_size=12`];
const resultPage = routes[`GET ${API}/api/v1/backtest/results?page=1&limit=20`];
const summary = routes[`GET ${API}/api/v1/backtest/performance`];
export async function launch(path: string, options: OpenOptions = {}, login = false) {
  let loggedIn = !login;
  const authStatus = () => ({ body: { authEnabled: login, loggedIn, passwordSet: true } });
  return open("./LegacyRoutesHarness.tsx", {
    platform: "macos", width: 1280, height: 820, locale: "zh-CN",
    ...options,
    host: { params: { url: `https://app.invalid${path}`, deploymentBase: "/console/" } },
    storage: { [SERVER_BASE_KEY]: API, "dsa.language.v1": "zh-CN", ...options.storage },
    network: {
      ...routes,
      [`GET ${API}/api/v1/auth/status`]: authStatus,
      [`GET ${API}/api/auth/status`]: authStatus,
      [`POST ${API}/api/auth/login`]: () => { loggedIn = true; return { body: { ok: true, authEnabled: true } }; },
      [`GET ${API}/api/v1/decision-signals?*`]: signalPage,
      [`GET ${API}/api/v1/backtest/results?*`]: resultPage,
      [`GET ${API}/api/v1/backtest/performance?*`]: summary,
      [`GET ${API}/api/v1/backtest/performance/600519*`]: summary,
    },
  });
}
export async function snapshot(app: Awaited<ReturnType<typeof open>>, id = "state") {
  await app.host.send("snapshot", { id });
  await app.waitUntil(() => Boolean(app.storage()[`legacy.routes.${id}`]));
  return JSON.parse(app.storage()[`legacy.routes.${id}`]!);
}
export function listRequests(app: Awaited<ReturnType<typeof open>>) {
  return app.requests().filter(r => r.url.includes("/api/v1/decision-signals?"));
}
export function resultRequests(app: Awaited<ReturnType<typeof open>>) {
  return app.requests().filter(r => r.url.includes("/api/v1/backtest/results?"));
}
