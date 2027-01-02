import { expect, test } from "nsh/test";
import { screeningResult } from "./VisualResearchPages.fixtures";
import { API, launch, snapshot, posts, hotspots, engine, fits, tabTo, ring, storedRunB } from "./ScreenerUrlA11y.support";

// Losing route hydration must change real controls and the explicit run payload.
test("screener login refresh restores configuration without running and preserves alias base hash", async () => {
  const path = "/console/screening?tab=run&market=us&strategy=us_momentum_quality&max_results=7&risk_enabled=false&portfolio_enabled=false#picks";
  const first = await launch(path, {}, true);
  await first.waitFor("输入管理员密码");
  const guarded = (await snapshot(first)).relative;
  first.dispose();
  const app = await launch(guarded, {}, true);
  await app.waitFor("输入管理员密码");
  await app.type("label:管理员密码", "local-stub-password");
  await app.keyboard.press("enter");
  await app.waitFor("label:展开保存的视图");
  expect(app.accessibility("role:tab[运行选股]")?.selected).toBe(true);
  expect(app.value("label:输出上限")).toBe("7");
  expect(posts(app).length).toBe(0);
  expect((await snapshot(app)).relative).toBe(path);
  await app.press("label:运行选股");
  await app.waitFor("示例银行");
  const request = posts(app)[0];
  const body = JSON.parse(request.body ?? "");
  expect(body.strategy).toBe("us_momentum_quality");
  expect(body.market).toBe("us");
  expect(body.max_results).toBe(7);
  expect(body.risk_enabled).toBe(false);
  expect(body.portfolio_diversity_enabled).toBe(false);
  expect(Array.isArray(body.rows)).toBe(true);
  expect((await snapshot(app, "ran")).relative).toBe("/console/screening?tab=run&market=us&strategy=us_momentum_quality&run_id=run-1&max_results=7&risk_enabled=false&portfolio_enabled=false#picks");
});

test("screener refreshes the exact successful run URL with GET only and stored identity", async () => {
  const app = await launch("/console/screening?tab=run&market=us&strategy=us_momentum_quality#picks");
  await app.waitFor("label:运行选股");
  await app.press("label:运行选股");
  await app.waitFor("示例银行");
  const emitted = (await snapshot(app)).relative;
  expect(emitted).toBe("/console/screening?tab=run&market=us&strategy=us_momentum_quality&run_id=run-1#picks");
  expect(posts(app).length).toBe(1);
  app.dispose();
  const refreshed = await launch(emitted);
  await refreshed.waitFor("label:运行选股");
  await refreshed.waitUntil(() => refreshed.requests().some(r => r.url.endsWith("/screening/history/run-1")) || refreshed.shows("尚未运行选股"));
  expect(refreshed.shows("尚未运行选股")).toBe(false);
  await refreshed.waitFor("label:展开 600001 选股依据");
  // The stored CN result must not be relabelled with the US form configuration.
  expect(refreshed.shows("双低选股")).toBe(true);
  expect(refreshed.shows("A 股")).toBe(true);
  expect(posts(refreshed).length).toBe(0);
  expect((await snapshot(refreshed)).relative).toBe(emitted);
});

test("screener Run A then local History B returns to B without another POST", async () => {
  const app = await launch("/console/screener?tab=run&strategy=dual_low", {
    network: {
      [`GET ${API}/api/v1/screening/history?limit=20`]: { body: { runs: [storedRunB] } },
      [`GET ${API}/api/v1/screening/history/run-2`]: { body: storedRunB },
    },
  });
  await app.waitFor("label:运行选股");
  await app.press("label:运行选股");
  await app.waitFor("示例银行");
  await app.press("role:tab[历史记录]");
  await app.press("label:查看选股运行 run-2");
  await app.waitFor("label:展开 US002 选股依据");
  await app.press("role:tab[运行选股]");
  expect((await snapshot(app)).relative).toBe("/console/screener?tab=run&strategy=dual_low&run_id=run-2");
  expect(app.shows("示例银行")).toBe(false);
  await app.waitFor("label:展开 US002 选股依据");
  expect(app.shows("Stored US Quality")).toBe(true);
  expect(app.shows("运行 run-2")).toBe(true);
  expect(app.shows("美股动量")).toBe(true);
  expect(posts(app).length).toBe(1);
});

for (const missing of [false, true]) {
  test(`screener restored run reports ${missing ? "missing saved result" : "read error"} instead of never-run`, async () => {
    const app = await launch("/console/screener?tab=run&run_id=run-2", {
      network: {
        [`GET ${API}/api/v1/screening/history/run-2`]: missing
          ? { body: { ...storedRunB, result: null } }
          : { status: 500, body: { message: "Stored run read failed" } },
      },
    });
    await app.waitFor("label:运行选股");
    await app.waitUntil(() => app.requests().some(r => r.url.endsWith("/screening/history/run-2")) || app.shows("尚未运行选股"));
    expect(app.shows("尚未运行选股")).toBe(false);
    await app.waitFor(missing ? "该运行没有保存结果" : "无法加载运行详情");
    expect(app.shows("Stored US Quality")).toBe(false);
    expect(posts(app).length).toBe(0);
    expect((await snapshot(app)).relative).toBe("/console/screener?tab=run&run_id=run-2");
  });
}

test("screener selected history restores stored identity without fabricating filters or running", async () => {
  const app = await launch("/console/screener?tab=history&market=us&strategy=us_momentum_quality&run_id=run-1&max_results=7");
  await app.waitFor("label:查看选股运行 run-1");
  expect(app.accessibility("role:tab[历史记录]")?.selected).toBe(true);
  await app.waitFor("label:展开 600001 选股依据");
  expect(app.shows("双低选股")).toBe(true);
  expect(app.requests().filter(r => r.url.includes("/screening/history?")).every(r => r.url.endsWith("?limit=20"))).toBe(true);
  expect(posts(app).length).toBe(0);
  const path = (await snapshot(app)).relative;
  app.dispose();
  const refreshed = await launch(path);
  await refreshed.waitFor("label:展开 600001 选股依据");
  expect(refreshed.requests().some(r => r.url.endsWith("/screening/history/run-1"))).toBe(true);
});

for (const strategy of ["not_in_catalog", "dual_low"]) {
  test(`screener rejects catalog invalid or cross-market strategy ${strategy}`, async () => {
    const app = await launch(`/console/screener?tab=run&market=us&strategy=${strategy}`);
    await app.waitFor("label:展开保存的视图");
    expect(app.accessibility("role:tab[运行选股]")?.selected).toBe(true);
    await app.press("label:运行选股");
    await app.waitFor("示例银行");
    expect(JSON.parse(posts(app)[0].body ?? "").strategy).toBe("us_momentum_quality");
    expect((await snapshot(app)).relative).toBe("/console/screener?tab=run&market=us&strategy=us_momentum_quality&run_id=run-1");
  });
}

test("screener market change selects a scoped strategy and clears stored run without rerun", async () => {
  const app = await launch("/console/screener?tab=run&strategy=dual_low&run_id=run-1");
  await app.waitFor("label:展开保存的视图");
  expect(app.accessibility("role:tab[运行选股]")?.selected).toBe(true);
  await tabTo(app, "label:选股市场");
  expect(app.accessibility("label:选股市场")?.role).toBe("combobox");
  await app.keyboard.press("space");
  expect(app.accessibility("label:选股市场")?.expanded).toBe(true);
  await app.keyboard.press("down");
  await app.keyboard.press("enter");
  expect((await snapshot(app)).relative).toBe("/console/screener?tab=run&market=us&strategy=us_momentum_quality");
  expect(posts(app).length).toBe(0);
});

test("screener saved view applies only supported configuration clears selected run and excludes drafts", async () => {
  const app = await launch("/console/screening?tab=history&run_id=run-1&token=private#history");
  await app.waitFor("label:展开保存的视图");
  await app.press("label:展开保存的视图");
  await app.type("label:视图名称", "private action draft");
  await app.press("label:载入视图 本地私有名称");
  expect((await snapshot(app)).relative).toBe("/console/screening?tab=run&market=us&strategy=us_momentum_quality&max_results=7&risk_enabled=false&portfolio_enabled=false#history");
  expect(app.value("label:输出上限")).toBe("7");
  expect(posts(app).length).toBe(0);
});

test("screener hotspot draft waits 350ms and does not leak on unrelated tab change", async () => {
  const app = await launch("/console/screener?tab=history", { clock: {} });
  await app.waitFor("label:查看选股运行 run-1");
  await app.press("role:tab[历史记录]");
  await engine(app);
  await app.type("label:热点来源", "eastmoney");
  await app.clock!.runFor(300);
  expect((await snapshot(app, "draft")).relative).toBe("/console/screener?tab=history");
  await app.press("role:tab[策略库]");
  expect((await snapshot(app, "tab")).relative).toBe("/console/screener");
  expect(hotspots(app)[hotspots(app).length - 1].url.includes("provider=")).toBe(false);
  await app.clock!.runFor(60);
  expect((await snapshot(app, "debounced")).relative).toBe("/console/screener?hotspot_provider=eastmoney");
  expect(hotspots(app)[hotspots(app).length - 1].url).toContain("provider=eastmoney");
});

test("screener URL history replaces hotspot draft and applied run controls and cancels stale timer", async () => {
  const app = await launch("/console/screener?tab=history&hotspot_provider=old&hotspot_top=4", { clock: {} });
  await app.waitFor("label:查看选股运行 run-1");
  await app.press("role:tab[历史记录]");
  await engine(app);
  await app.clear("label:热点来源");
  await app.type("label:热点来源", "stale");
  await app.host.send("address", { url: "https://app.invalid/console/screener?tab=history&hotspot_provider=new&hotspot_top=8", reason: "back" });
  await app.clock!.runFor(500);
  expect(app.value("label:热点来源")).toBe("new");
  expect(hotspots(app)[hotspots(app).length - 1].url).toContain("provider=new&top=8");
  expect((await snapshot(app)).relative).toBe("/console/screener?tab=history&hotspot_provider=new&hotspot_top=8");
  await app.host.send("address", { url: "https://app.invalid/console/screener?tab=run&market=us&strategy=us_momentum_quality&max_results=3&risk_enabled=false", reason: "forward" });
  await app.waitFor("label:输出上限");
  expect(app.value("label:输出上限")).toBe("3");
  expect(posts(app).length).toBe(0);
});

test("screener hotspot Enter applies immediately and disposing page cancels pending draft", async () => {
  const app = await launch("/console/screener?tab=history#engine", { clock: {} });
  await app.waitFor("label:查看选股运行 run-1");
  await app.press("role:tab[历史记录]");
  await engine(app);
  await app.type("label:热点来源", "eastmoney");
  await app.keyboard.press("enter");
  expect((await snapshot(app)).relative).toBe("/console/screener?tab=history&hotspot_provider=eastmoney#engine");
  await app.clear("label:热点来源");
  await app.type("label:热点来源", "stale");
  await app.host.send("navigate", { id: "home" });
  await app.clock!.runFor(500);
  expect((await snapshot(app, "away")).relative).toBe("/console/");
});

test("screener catalogue search restores and applies safe query without leaking snapshot or unknown state", async () => {
  const app = await launch("/console/screening?search=missing&token=private#catalog");
  await app.waitFor("label:搜索策略");
  expect(app.value("label:搜索策略")).toBe("missing");
  expect(app.shows("没有匹配的选股策略")).toBe(true);
  await app.clear("label:搜索策略");
  await app.type("label:搜索策略", "双低");
  await app.keyboard.press("enter");
  expect((await snapshot(app)).relative).toBe("/console/screening?search=%E5%8F%8C%E4%BD%8E#catalog");
  await app.host.send("address", { url: "https://other.invalid/console/screener?tab=run" });
  expect((await snapshot(app, "external")).relative).toBe("/console/screening?search=%E5%8F%8C%E4%BD%8E#catalog");
});

test("screener catalogue typing retains spaces between words and ordinary punctuation", async () => {
  const app = await launch("/console/screener?token=excluded#catalog");
  await app.waitFor("label:搜索策略");
  await app.type("label:搜索策略", "Alpha");
  await app.type("label:搜索策略", " ");
  expect(app.value("label:搜索策略")).toBe("Alpha ");
  await app.type("label:搜索策略", " value P/E (quality) 10%");
  expect(app.value("label:搜索策略")).toBe("Alpha  value P/E (quality) 10%");
  expect((await snapshot(app)).relative).toBe("/console/screener?search=Alpha%20%20value%20P%2FE%20(quality)%2010%25#catalog");
  expect(app.shows("没有匹配的选股策略")).toBe(true);
  expect(posts(app).length).toBe(0);
});

test("screener catalogue search matches the real US description comma and remounts it", async () => {
  const app = await launch("/console/screener?market=us#catalog");
  await app.waitFor("label:搜索策略");
  await app.type("label:搜索策略", "2");
  await app.type("label:搜索策略", ",");
  expect(app.value("label:搜索策略")).toBe("2,");
  await app.type("label:搜索策略", "000");
  expect(app.value("label:搜索策略")).toBe("2,000");
  expect(app.shows("label:查看策略 美股动量")).toBe(true);
  expect(app.shows("没有匹配的选股策略")).toBe(false);
  const emitted = (await snapshot(app)).relative;
  expect(emitted).toBe("/console/screener?market=us&search=2%2C000#catalog");
  expect(posts(app).length).toBe(0);
  app.dispose();
  const refreshed = await launch(emitted);
  await refreshed.waitFor("label:搜索策略");
  expect(refreshed.value("label:搜索策略")).toBe("2,000");
  expect(refreshed.shows("label:查看策略 美股动量")).toBe(true);
  expect(posts(refreshed).length).toBe(0);
});

test("screener malformed duplicate and unsupported params default safely before explicit run", async () => {
  const app = await launch("/console/screener?tab=run&market=us&market=cn&strategy=bad%26note%3Dprivate&max_results=999&risk_enabled=false&risk_enabled=true&portfolio_enabled=false&hotspot_top=999&hotspot_provider=%ZZ&rows=private&run_id=bad%2Fid");
  await app.waitFor("label:展开保存的视图");
  expect(app.accessibility("role:tab[运行选股]")?.selected).toBe(true);
  await app.press("label:运行选股");
  await app.waitFor("示例银行");
  const body = JSON.parse(posts(app)[0].body ?? "");
  expect(body.strategy).toBe("dual_low");
  expect(body.market).toBe("cn");
  expect(body.max_results).toBe(undefined);
  expect(body.risk_enabled).toBe(true);
  expect(body.portfolio_diversity_enabled).toBe(false);
  expect((await snapshot(app)).relative).toBe("/console/screener?tab=run&run_id=run-1&portfolio_enabled=false");
});

test("screener cannot run or check when catalogue has no strategy for the URL market", async () => {
  const app = await launch("/console/screener?tab=run&market=us&strategy=unknown", {
    network: { [`GET ${API}/api/v1/screening/strategies`]: { body: { strategies: [] } } },
  });
  await app.waitFor("label:展开保存的视图");
  expect(app.accessibility("label:运行选股")?.disabled).toBe(true);
  await app.press("role:tab[硬过滤检查]");
  expect(app.accessibility("label:检查硬过滤条件")?.disabled).toBe(true);
  expect(posts(app).length).toBe(0);
});

test("screener configuration or URL history clears an earlier explicit result instead of relabelling it", async () => {
  const app = await launch("/console/screener?tab=run&strategy=dual_low");
  await app.waitFor("label:运行选股");
  await app.press("label:运行选股");
  await app.waitFor("示例银行");
  await app.press("label:启用风险覆盖");
  expect((await snapshot(app)).relative).toBe("/console/screener?tab=run&strategy=dual_low&risk_enabled=false");
  expect(app.shows("示例银行")).toBe(false);
  await app.press("label:运行选股");
  await app.waitFor("示例银行");
  await app.host.send("address", { url: "https://app.invalid/console/screener?tab=run&market=us&strategy=us_momentum_quality&max_results=3", reason: "back" });
  expect(app.shows("示例银行")).toBe(false);
  expect(app.value("label:输出上限")).toBe("3");
  expect(posts(app).length).toBe(2);
});

test("screener delayed explicit run cannot overwrite a newer URL history intent", async () => {
  const app = await launch("/console/screener?tab=run&strategy=dual_low", {
    clock: {}, network: { [`POST ${API}/api/v1/screening/screen`]: { body: screeningResult, delay: 1000 } },
  });
  await app.waitFor("label:运行选股");
  await app.press("label:运行选股");
  await app.waitUntil(() => posts(app).length === 1);
  const path = "/console/screener?tab=run&market=us&strategy=us_momentum_quality&max_results=3";
  await app.host.send("address", { url: `https://app.invalid${path}`, reason: "back" });
  await app.clock!.runFor(1500);
  expect((await snapshot(app)).relative).toBe(path);
  expect(app.shows("示例银行")).toBe(false);
  expect(app.value("label:输出上限")).toBe("3");
});

for (const colorScheme of ["light", "dark"] as const) {
  test(`screener compact 375px filters catalogue history saved views and dialog stay contained ${colorScheme}`, async () => {
    const app = await launch("/console/screener", { width: 375, height: 640, colorScheme });
    await app.waitFor("label:搜索策略");
    for (const label of ["策略市场", "搜索策略", "查看策略 双低选股"]) expect(fits(app.layout(`label:${label}`), 375)).toBe(true);
    await app.press("label:展开保存的视图");
    for (const label of ["视图名称", "载入视图 本地私有名称", "删除视图 本地私有名称"]) expect(fits(app.layout(`label:${label}`), 375)).toBe(true);
    await app.press("label:删除视图 本地私有名称");
    expect(fits(app.layout("role:alertdialog"), 375)).toBe(true);
    await app.keyboard.press("escape");
    await app.press("role:tab[历史记录]");
    await app.press("label:查看选股运行 run-1");
    await app.waitFor("label:展开 600001 选股依据");
    for (const label of ["查看选股运行 run-1", "后续动作前 N 名", "展开 600001 选股依据"]) expect(fits(app.layout(`label:${label}`), 375)).toBe(true);
    await engine(app);
    for (const label of ["热点来源", "热点数量", "加载市场热点"]) expect(fits(app.layout(`label:${label}`), 375)).toBe(true);
    await app.press("role:tab[运行选股]");
    for (const label of ["选股市场", "选股策略", "输出上限", "快照数组 JSON"]) expect(fits(app.layout(`label:${label}`), 375)).toBe(true);
    expect(app.layout("label:运行选股")?.height).toBe(28);
    await app.press("role:tab[硬过滤检查]");
    await app.press("label:检查硬过滤条件");
    await app.waitFor("label:硬过滤检查明细");
    expect(fits(app.layout("label:硬过滤横向滚动"), 375)).toBe(true);
    expect(app.accessibility("label:硬过滤横向滚动")?.role).toBe("region");
  });
}

test("screener keyboard disclosures expose expanded and delete cancel returns focus without writes", async () => {
  const app = await launch("/console/screener", { width: 375, height: 640 });
  await app.waitFor("label:搜索策略");
  await tabTo(app, "label:查看策略 双低选股");
  expect(app.accessibility("label:查看策略 双低选股")?.expanded).toBe(false);
  await app.keyboard.press("enter");
  expect(app.accessibility("label:查看策略 双低选股")?.expanded).toBe(true);
  await app.keyboard.press("enter");
  expect(app.accessibility("label:查看策略 双低选股")?.expanded).toBe(false);
  await tabTo(app, "label:展开保存的视图");
  await app.keyboard.press("enter");
  await tabTo(app, "label:删除视图 本地私有名称");
  await app.keyboard.press("enter");
  await app.waitFor("role:alertdialog");
  await app.keyboard.press("escape");
  await app.waitFor("role:alertdialog", { state: "gone" });
  expect(ring(app, "label:删除视图 本地私有名称")).toBe(true);
  await app.keyboard.press("enter");
  await app.waitFor("role:alertdialog");
  await tabTo(app, "label:取消删除视图");
  await app.keyboard.press("enter");
  await app.waitFor("role:alertdialog", { state: "gone" });
  expect(ring(app, "label:删除视图 本地私有名称")).toBe(true);
  expect(app.requests().some(r => r.method === "DELETE")).toBe(false);
  await app.press("role:tab[历史记录]");
  await tabTo(app, "label:查看选股运行 run-1");
  await app.keyboard.press("enter");
  await app.waitFor("label:展开 600001 选股依据");
  await tabTo(app, "label:展开 600001 选股依据");
  expect(app.accessibility("label:展开 600001 选股依据")?.expanded).toBe(false);
  await app.keyboard.press("enter");
  expect(app.accessibility("label:收起 600001 选股依据")?.expanded).toBe(true);
  await app.keyboard.press("enter");
  expect(app.accessibility("label:展开 600001 选股依据")?.expanded).toBe(false);
});
