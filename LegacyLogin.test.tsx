import { expect, open, test } from "nsh/test";
import { API } from "./VisualResearchPages.support";
import { legacyRoutes } from "./LegacyRoutes.support";
import { SERVER_BASE_KEY } from "./src/server-config";

async function launch(path: string, auth = { loggedIn: false }) {
  const authStatus = () => ({ body: { authEnabled: true, loggedIn: auth.loggedIn, passwordSet: true, passwordChangeable: true, setupState: "enabled" } });
  return open("./LegacyRoutesHarness.tsx", {
    platform: "macos", width: 1280, height: 820,
    host: { params: { url: `https://app.invalid${path}` } },
    storage: { [SERVER_BASE_KEY]: API },
    network: { ...legacyRoutes(true),
      [`GET ${API}/api/auth/status`]: authStatus,
      [`GET ${API}/api/v1/auth/status`]: authStatus,
      [`POST ${API}/api/auth/login`]: () => { auth.loggedIn = true; return { body: { ok: true, authEnabled: true } }; },
    },
  });
}
async function snapshot(app: Awaited<ReturnType<typeof open>>, id = "state") {
  await app.host.send("snapshot", { id });
  await app.waitUntil(() => Boolean(app.storage()[`legacy.routes.${id}`]));
  return JSON.parse(app.storage()[`legacy.routes.${id}`]!);
}
async function login(app: Awaited<ReturnType<typeof open>>) {
  await app.waitFor("输入管理员密码");
  await app.type("label:管理员密码", "fixture-pass");
  await app.press("label:登录");
  await app.waitUntil(() => !app.shows("输入管理员密码"));
}
test("legacy login: authoritative unauthenticated recheck overrides successful login", async () => {
  const auth = { loggedIn: false };
  const path = "/chat?stock=600519&name=Example&recordId=17";
  const app = await launch(path, auth);
  await login(app);
  await app.waitUntil(() => app.requests().filter((r) => r.url.endsWith("/auth/status")).length >= 3);
  expect((await snapshot(app, "before-recheck")).relative).toBe(path);
  auth.loggedIn = false;
  await app.host.send("recheck");
  await app.waitFor("输入管理员密码");
  expect((await snapshot(app, "after-recheck")).relative).toBe(`/login?return=${encodeURIComponent(path)}`);
});
for (const [path, id] of [
  ["/chat?stock=600519&name=Example&recordId=17", "agent"],
  ["/?stock=600519&recordId=17&queryId=q-17&createdAt=2027-01-01T00%3A00%3A00Z", "home"],
  ["/decision-signals?sourceReportId=17", "signals"],
  ["/decision-signals?source_report_id=17", "signals"],
  ["/chat?stock=600519&report=7#detail", "agent"],
  ["/console/screening?strategy=dual_low#run", "screener"],
  ["/console/decision-signals?status=open#list", "signals"],
]) {
  test(`legacy login: returns to complete ${path}`, async () => {
    const app = await launch(path);
    await app.waitFor("输入管理员密码");
    const base = path.startsWith("/console/") ? "/console/" : "/";
    expect((await snapshot(app)).address).toBe(`https://app.invalid${base}login?return=${encodeURIComponent(path)}`);
    await login(app);
    const state = await snapshot(app, "entered");
    expect(state.route).toBe(id);
    expect(state.relative).toBe(path);
    expect(state.address).toBe(`https://app.invalid${path}`);
    expect(state.writes).toEqual([
      { url: `https://app.invalid${base}login?return=${encodeURIComponent(path)}`, history: "replace" },
      { url: `https://app.invalid${path}`, history: "replace" },
    ]);
  });
}
test("legacy login: original redirect parameter returns complete legacy URL", async () => {
  const path = "/chat?stock=600519&name=Example&recordId=17";
  const app = await launch(`/login?redirect=${encodeURIComponent(path)}`);
  await login(app);
  const state = await snapshot(app);
  expect(state.relative).toBe(path);
  expect(state.writes).toEqual([{ url: `https://app.invalid${path}`, history: "replace" }]);
});
test("legacy login: generated return takes precedence over legacy redirect", async () => {
  const path = "/decision-signals?sourceReportId=17";
  const app = await launch(`/login?redirect=${encodeURIComponent("/chat")}&return=${encodeURIComponent(path)}`);
  await login(app);
  expect((await snapshot(app)).relative).toBe(path);
});
test("legacy login: guard then reload then login preserves complete return URL", async () => {
  const path = "/console/chat?stock=600519&name=Example&recordId=17#detail";
  const first = await launch(path);
  await first.waitFor("输入管理员密码");
  const guarded = await snapshot(first);
  first.dispose();
  const app = await launch(guarded.relative);
  await login(app);
  const state = await snapshot(app);
  expect(state.relative).toBe(path);
  expect(state.writes).toEqual([{ url: `https://app.invalid${path}`, history: "replace" }]);
});
test("legacy login: refresh retains a safe return address in the login URL", async () => {
  const path = "/console/chat?stock=600519&report=7#detail";
  const app = await launch(`/console/login?return=${encodeURIComponent(path)}`);
  await login(app);
  expect((await snapshot(app)).relative).toBe(path);
});
test("legacy login: back and forward while logged out capture the latest requested address", async () => {
  const app = await launch("/console/login");
  await app.waitFor("输入管理员密码");
  for (const [index, path] of ["/console/decision-signals?status=open#list", "/console/screening?strategy=dual_low#run", "/console/chat?report=7#detail"].entries()) {
    await app.host.send("address", { url: `https://app.invalid${path}` });
    const state = await snapshot(app, String(index));
    expect(state.route).toBe("login");
    expect(state.relative).toBe(`/console/login?return=${encodeURIComponent(path)}`);
  }
});
for (const target of ["https://evil.invalid/", "//evil.invalid/", "/\\evil.invalid/", "/other/chat", "/console/../chat", "/console/%2e%2e/chat", "/console/%2f%2fevil.invalid", "/console/%5cevil", "/console/login", "javascript:alert(1)"]) {
  test(`legacy login: rejects unsafe return ${target}`, async () => {
    const app = await launch(`/console/login?return=${encodeURIComponent(target)}`);
    await login(app);
    const state = await snapshot(app);
    expect(state.route).toBe("home");
    expect(state.relative).toBe("/console/");
    expect(state.address).toBe("https://app.invalid/console/");
    expect(app.openedUrls().length).toBe(0);
  });
}
