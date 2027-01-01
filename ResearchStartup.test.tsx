import { expect, open, test, type App, type StubResponse } from "nsh/test";
import { API, researchRoutes } from "./VisualResearchPages.support";
import { launch, launchOptions, longLine } from "./ResearchUiFixes.support";

function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (reason: unknown) => void;
  const promise = new Promise<T>((done, fail) => { resolve = done; reject = fail; });
  return { promise, resolve, reject };
}
function controlledStartup() {
  const auth = deferred<StubResponse>();
  const embedded = deferred<string>();
  return {
    options: { authResponse: auth.promise, embeddedStart: embedded.promise },
    releaseAuth: () => auth.resolve(researchRoutes()[`GET ${API}/api/v1/auth/status`]),
    releaseEmbedded: () => embedded.resolve(API),
  };
}
function noWrites(app: App) {
  expect(app.requests().filter((request) => request.method !== "GET")).toEqual([]);
}
test("[headless controlled] raw open can precede Home while auth and embedded startup are pending", async () => {
  const startup = controlledStartup();
  try {
    const app = await open("./App.tsx", launchOptions("light", startup.options));
    expect(app.shows("label:今日概览")).toBe(true);
    expect(app.shows("text:正在检查登录状态…")).toBe(true);
    expect(app.shows("role:tab[分析任务]")).toBe(false);
    await expect(app.press("role:tab[分析任务]").catch((error) => {
      console.log(`CONTROLLED RAW OPEN ${error.message}`);
      throw error;
    })).rejects.toMatchObject({ code: "ERR_NSH_TEST_NOT_FOUND" });
    noWrites(app);

    // Native startup stays held: only auth completion brings the real Home.
    startup.releaseAuth();
    await app.waitFor("role:tab[分析任务]");
    await app.press("role:tab[分析任务]");
    await app.press("label:查看报告 1");
    await app.waitFor("text:贵州茅台分析");
    expect(app.shows(`text:${longLine}`)).toBe(true);
    noWrites(app);
  } finally {
    startup.releaseAuth();
    startup.releaseEmbedded();
  }
});
test("[headless controlled] launch waits for Home before returning during slow native startup", async () => {
  const startup = controlledStartup();
  const opened = deferred<App>();
  let settled = false;
  const launching = launch("light", startup.options, (app) => opened.resolve(app)).then((app) => {
    settled = true;
    return app;
  });
  // If open fails before onOpened, reject the observer too rather than hanging.
  // The original launching promise is still awaited below, preserving failure.
  void launching.catch(opened.reject);
  try {
    const app = await opened.promise;
    // Drain a driver turn rather than guessing how long startup takes.
    await app.wait(0);
    expect(app.shows("label:今日概览")).toBe(true);
    expect(app.shows("text:正在检查登录状态…")).toBe(true);
    expect(app.shows("role:tab[分析任务]")).toBe(false);
    console.log(`CONTROLLED LAUNCH before auth release: settled=${settled}`);
    expect(settled).toBe(false);
    noWrites(app);

    startup.releaseAuth();
    const ready = await launching;
    expect(ready.shows("role:tab[分析任务]")).toBe(true);
    await ready.press("role:tab[分析任务]");
    await ready.waitFor("text:task-1");
    noWrites(ready);
  } finally {
    startup.releaseAuth();
    startup.releaseEmbedded();
    console.log("CONTROLLED LAUNCH released auth and embedded startup");
    await launching;
  }
});
test("launcher smoke without module mocks", async () => {
  const app = await launch("light");
  expect(app.shows("role:tab[分析任务]")).toBe(true);
  await app.press("role:tab[分析任务]");
  await app.waitFor("text:task-1");
  noWrites(app);
});
