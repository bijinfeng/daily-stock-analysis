import { expect, open, test } from "nsh/test";
import { API } from "./VisualResearchPages.support";
import { legacyRoutes } from "./LegacyRoutes.support";
import { SERVER_BASE_KEY } from "./src/server-config";

async function launch(path: string, deploymentBase?: string) {
  return open("./LegacyRoutesHarness.tsx", {
    platform: "macos", width: 1280, height: 820,
    host: { params: { url: `https://app.invalid${path}`, deploymentBase } },
    storage: { [SERVER_BASE_KEY]: API },
    network: legacyRoutes(),
  });
}
async function snapshot(app: Awaited<ReturnType<typeof open>>, id = "state") {
  await app.host.send("snapshot", { id });
  await app.waitUntil(() => Boolean(app.storage()[`legacy.routes.${id}`]));
  return JSON.parse(app.storage()[`legacy.routes.${id}`]!);
}

for (const [path, deploymentBase, unknown, next] of [
  ["/console", "/console/", false, "/console/backtest"],
  ["/missing/", "/", true, "/backtest"],
  ["/console/missing/", "/console/", true, "/console/backtest"],
  // No trusted metadata: an arbitrary trailing slash is not proof of a base.
  ["/missing/", undefined, true, "/backtest"],
  ["/console/missing/", undefined, true, "/backtest"],
  ["/console", undefined, true, "/backtest"],
] as const) {
  test(`legacy route: launch base ${path} metadata ${deploymentBase}`, async () => {
    const app = await launch(path, deploymentBase);
    expect((await snapshot(app)).unknown).toBe(unknown);
    await app.host.send("navigate", { id: "backtest" });
    expect((await snapshot(app, "next")).address).toBe(`https://app.invalid${next}`);
  });
}

test("legacy route: browser address moves retain launch base and full URL", async () => {
  const app = await launch("/console/chat?report=7#detail");
  for (const [index, [path, id, unknown]] of [
    ["/console/decision-signals?status=open#list", "signals", false],
    ["/console/missing?x=1#lost", "home", true],
    ["/outside/agent?x=1", "home", true],
    ["/console/chat?report=7#detail", "agent", false],
    ["/console/?period=today#overview", "home", false],
  ].entries()) {
    await app.host.send("address", { url: `https://app.invalid${path}` });
    const state = await snapshot(app, String(index));
    expect(state.route).toBe(id);
    expect(state.unknown).toBe(unknown);
    expect(state.relative).toBe(path);
  }
  await app.host.send("navigate", { id: "backtest" });
  expect((await snapshot(app, "final")).address).toBe("https://app.invalid/console/backtest");
});

test("legacy route: registered web open resolves full deployment Home URL", async () => {
  const app = await launch("/console/", "/console/");
  const path = "/console/?period=today#overview";
  await app.host.send("address", { event: "open", url: `https://app.invalid${path}` });
  const state = await snapshot(app);
  expect(state.route).toBe("home");
  expect(state.unknown).toBe(false);
  expect(state.relative).toBe(path);
  expect(state.address).toBe(`https://app.invalid${path}`);
});
test("legacy route: registered custom-scheme open retains deployment base and URL suffix", async () => {
  const app = await launch("/console/", "/console/");
  await app.host.send("address", { event: "open", url: "dsa://app/chat?stock=600519&recordId=17#detail" });
  const state = await snapshot(app);
  expect(state.route).toBe("agent");
  expect(state.unknown).toBe(false);
  expect(state.relative).toBe("/console/chat?stock=600519&recordId=17#detail");
});

test("legacy route: mobile navigation mirrors the new address only after sheet close", async () => {
  const app = await launch("/console/chat?report=7#detail");
  await app.host.send("navigate", { id: "signals", mobile: true });
  const pending = await snapshot(app, "pending");
  expect(pending.route).toBe("signals");
  expect(pending.address).toBe("https://app.invalid/console/chat?report=7#detail");
  await app.host.send("flush");
  expect((await snapshot(app, "flushed")).address).toBe("https://app.invalid/console/signals");
});

test("legacy route: newer mobile intent survives the delayed old-address pop", async () => {
  const app = await launch("/console/chat?report=7#detail");
  await app.host.send("navigate", { id: "signals", mobile: true });
  await app.host.send("navigate", { id: "login", history: "replace" });
  await app.host.send("address", { url: "https://app.invalid/console/chat?report=7#detail", reason: "back" });
  expect((await snapshot(app, "before-flush")).route).toBe("login");
  await app.host.send("flush");
  const state = await snapshot(app);
  expect(state.route).toBe("login");
  expect(state.address).toBe("https://app.invalid/console/login");
  expect(state.writes).toEqual([{ url: "https://app.invalid/console/login", history: "replace" }]);
});

test("legacy route: a browser address move cancels pending mobile navigation", async () => {
  const app = await launch("/console/chat?report=7#detail");
  await app.host.send("navigate", { id: "signals", mobile: true });
  await app.host.send("address", { url: "https://app.invalid/console/backtest?report=7#result" });
  await app.host.send("flush");
  const state = await snapshot(app);
  expect(state.route).toBe("backtest");
  expect(state.address).toBe("https://app.invalid/console/backtest?report=7#result");
});

test("legacy route: unwinding the sheet address retains its pending page", async () => {
  const app = await launch("/console/chat?report=7#detail");
  await app.host.send("navigate", { id: "signals", mobile: true });
  await app.host.send("address", { url: "https://app.invalid/console/chat?report=7#detail" });
  await app.host.send("flush");
  const state = await snapshot(app);
  expect(state.route).toBe("signals");
  expect(state.address).toBe("https://app.invalid/console/signals");
});

for (const base of ["/", "/console/"]) {
  for (const [tail, route] of [["chat", "agent"], ["screening", "screener"], ["decision-signals", "signals"], ["agent", "agent"], ["backtest", "backtest"]]) {
    test(`legacy route: ${base}${tail} preserves its complete address`, async () => {
      const path = `${base}${tail}?stock=600519&report=7#detail`;
      const app = await launch(path);
      const state = await snapshot(app);
      expect(state.route).toBe(route);
      expect(state.unknown).toBe(false);
      expect(state.relative).toBe(path);
      expect(state.address).toBe(`https://app.invalid${path}`);
    });
  }
  test(`legacy route: unknown ${base}missing returns to deployment home`, async () => {
    const app = await launch(`${base}missing?x=1#lost`, base);
    await app.waitFor("页面未找到");
    expect((await snapshot(app)).unknown).toBe(true);
    await app.press("返回今日概览");
    expect((await snapshot(app, "home")).address).toBe(`https://app.invalid${base}`);
  });
}
