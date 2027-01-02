import { expect, test, type App } from "nsh/test";

function keyboardRing(app: App, selector: string) {
  return app.viewStyle(selector)?.boxShadow?.some(layer => layer.spread > 0) ?? false;
}
async function tabTo(app: App, selector: string) {
  for (let i = 0; i < 50 && !keyboardRing(app, selector); i += 1) await app.keyboard.press("tab");
  expect(keyboardRing(app, selector)).toBe(true);
}

function contained(frame: { x: number; width: number } | null, width: number) {
  return !!frame && frame.width > 0 && frame.x >= 0 && frame.x + frame.width <= width + 1;
}
import { launch, snapshot, listRequests, resultRequests } from "./SignalsBacktestUrl.support";
import { decodeSignalsQuery, encodeSignalsQuery, decodeBacktestQuery, encodeBacktestQuery } from "./src/route-query";

// Dropping a supported ID/enum, accepting ambiguous aliases, or serializing a
// mutation draft must change these independently hand-derived addresses.
test("signals codec validates report aliases, phase enums and sensitive unknown fields", () => {
  const clean = (query: string) => encodeSignalsQuery(decodeSignalsQuery(`/signals?${query}`));
  expect(clean("sourceReportId=17&status=active&market_phase=intraday&note=private&token=private")).toBe("status=active&source_report_id=17&market_phase=intraday");
  for (const phase of ["premarket", "intraday", "lunch_break", "closing_auction", "postmarket", "non_trading", "unknown"]) {
    expect(clean(`market_phase=${phase}`)).toBe(`market_phase=${phase}`);
  }
  for (const id of ["0", "-1", "1.2", "1e2", "9007199254740992", "abc", "%ZZ"]) {
    expect(clean(`source_report_id=${id}&status=active`)).toBe("status=active");
  }
  expect(clean("source_report_id=17&sourceReportId=18&status=active")).toBe("status=active");
  expect(clean("sourceReportId=17&sourceReportId=17&market_phase=bogus")).toBe("");
  expect(clean("source_report_id=9007199254740991")).toBe("source_report_id=9007199254740991");
  expect(clean("market_phase=intraday&market_phase=premarket&status=active")).toBe("status=active");
  expect(clean("source_report_id=17&sourceReportId=%ZZ&status=active")).toBe("status=active");
  expect(clean("status=%ZZ&status=active")).toBe("");
});

test("query codecs reject bare duplicate keys and aliases in either order", () => {
  for (const query of ["status&status=active", "status=active&status"]) {
    expect(encodeSignalsQuery(decodeSignalsQuery(`/signals?${query}`))).toBe("");
  }
  expect(encodeSignalsQuery(decodeSignalsQuery("/signals?source_report_id&sourceReportId=17&status=active"))).toBe("status=active");
  expect(encodeSignalsQuery(decodeSignalsQuery("/signals?sourceReportId=17&source_report_id&status=active"))).toBe("status=active");
  expect(encodeBacktestQuery(decodeBacktestQuery("/backtest?window&window=10&tab=evaluation"))).toBe("tab=evaluation");
});

test("query codecs retain filters after a literal question mark in an unknown value", () => {
  expect(encodeSignalsQuery(decodeSignalsQuery("/signals?note=why?&status=active#list"))).toBe("status=active");
  expect(encodeBacktestQuery(decodeBacktestQuery("/backtest?note=why?&tab=evaluation&window=10#results"))).toBe("tab=evaluation&window=10");
});

test("backtest codec drops impossible dates, reverse ranges, duplicates and unsupported phase", () => {
  const clean = (query: string) => encodeBacktestQuery(decodeBacktestQuery(`/backtest?${query}`));
  expect(clean("tab=evaluation&code=aapl&window=10&from=2024-02-29&to=2024-03-01&phase=intraday&note=private")).toBe("tab=evaluation&code=AAPL&window=10&from=2024-02-29&to=2024-03-01");
  expect(clean("from=2026-02-29&to=2026-12-32&window=11")).toBe("");
  expect(clean("from=2026-12-31&to=2026-12-01")).toBe("");
  expect(clean("from=2026-12-01&from=2026-12-02&code=bad%26token%3Dsecret")).toBe("");
});

test("signals legacy report alias remains visible, AND-filtered and independently resettable", async () => {
  const app = await launch("/console/signals?sourceReportId=17&status=active");
  await app.waitFor("贵州茅台");
  expect(listRequests(app)[listRequests(app).length - 1].url).toContain("source_report_id=17");
  expect(app.shows("来源报告 #17")).toBe(true);
  await app.press("label:清除报告筛选");
  expect((await snapshot(app)).relative).toBe("/console/signals?status=active");
  expect(listRequests(app)[listRequests(app).length - 1].url.includes("source_report_id")).toBe(false);
});

test("signals login guard, refresh and login preserve the applied status request", async () => {
  const path = "/console/decision-signals?source_report_id=17&status=active#list";
  const first = await launch(path, {}, true);
  await first.waitFor("输入管理员密码");
  const guarded = (await snapshot(first)).relative;
  first.dispose();
  const app = await launch(guarded, {}, true);
  await app.waitFor("输入管理员密码");
  await app.type("label:管理员密码", "fixture-pass");
  await app.keyboard.press("enter");
  await app.waitFor("贵州茅台");
  expect((await snapshot(app)).relative).toBe(path);
  expect(listRequests(app)[listRequests(app).length - 1].url).toContain("status=active");
  expect(listRequests(app)[listRequests(app).length - 1].url).toContain("source_report_id=17");
});

test("backtest login refresh restores applied dates window and stock", async () => {
  const path = "/console/backtest?tab=evaluation&code=600519&window=10&from=2026-12-01&to=2026-12-31#results";
  const first = await launch(path, {}, true);
  await first.waitFor("输入管理员密码");
  const guarded = (await snapshot(first)).relative;
  first.dispose();
  const app = await launch(guarded, {}, true);
  await app.waitFor("输入管理员密码");
  await app.type("label:管理员密码", "fixture-pass");
  await app.keyboard.press("enter");
  await app.waitFor("贵州茅台");
  expect((await snapshot(app)).relative).toBe(path);
  expect(app.accessibility("role:tab[建议后验]")?.selected).toBe(true);
  const request = resultRequests(app)[resultRequests(app).length - 1].url;
  for (const field of ["code=600519", "eval_window_days=10", "analysis_date_from=2026-12-01", "analysis_date_to=2026-12-31"]) expect(request).toContain(field);
});

test("backtest keyboard tabs and forward navigation retain applied filters", async () => {
  const path = "/console/backtest?tab=evaluation&code=600519&window=10&from=2026-12-01#results";
  const app = await launch(path);
  await app.waitFor("贵州茅台");
  // Tabs use roving focus: Tab enters the selected item; arrows select peers.
  await tabTo(app, "role:tab[建议后验]");
  await app.keyboard.press("left");
  expect(app.accessibility("role:tab[参数回测]")?.selected).toBe(true);
  expect((await snapshot(app, "parameterized")).relative).toBe("/console/backtest?code=600519&window=10&from=2026-12-01#results");
  await app.keyboard.press("right");
  expect(app.accessibility("role:tab[建议后验]")?.selected).toBe(true);
  expect((await snapshot(app, "evaluation")).relative).toBe(path);
  await app.host.send("address", { url: "https://app.invalid/console/backtest?tab=evaluation&window=20", reason: "back" });
  await app.waitUntil(() => resultRequests(app)[resultRequests(app).length - 1].url.includes("eval_window_days=20"));
  await app.host.send("address", { url: `https://app.invalid${path}`, reason: "forward" });
  await app.waitUntil(() => resultRequests(app)[resultRequests(app).length - 1].url.includes("analysis_date_from=2026-12-01"));
  expect(app.value("label:筛选代码")).toBe("600519");
  expect(app.value("label:后验开始日期")).toBe("2026-12-01");
});

for (const colorScheme of ["light", "dark"] as const) {
  test(`signals 375px compact filters and keyboard dialog focus recovery ${colorScheme}`, async () => {
    const app = await launch("/console/signals", { width: 375, height: 640, colorScheme });
    await app.waitFor("贵州茅台");
    for (const label of ["按市场筛选", "按操作筛选", "按状态筛选", "按来源筛选", "按市场时段筛选", "按股票代码筛选"]) {
      expect(contained(app.layout(`label:${label}`), 375)).toBe(true);
    }
    // Move through the actual keyboard order from code input to apply button.
    await app.type("label:按股票代码筛选", "600519");
    await app.keyboard.press("tab");
    await app.keyboard.press("enter");
    expect((await snapshot(app)).relative).toBe("/console/signals?stock_code=600519");
    // Eight reverse tabs from Apply: code, phase, source, status, action,
    // market, refresh, create. This checks actual keyboard focus, not a tap.
    for (let i = 0; i < 8; i += 1) await app.keyboard.press("shift+tab");
    expect(keyboardRing(app, "label:新建决策信号")).toBe(true);
    await app.keyboard.press("enter");
    await app.waitFor("新建决策信号对话框");
    expect(contained(app.layout("label:新建决策信号对话框"), 375)).toBe(true);
    expect(app.accessibility("label:新建决策信号对话框")?.role).toBe("dialog");
    await app.keyboard.press("escape");
    await app.waitFor("label:新建决策信号对话框", { state: "gone" });
    // Return must activate the surviving opener, not a hidden dialog control.
    await app.keyboard.press("enter");
    expect(app.shows("label:新建决策信号对话框")).toBe(true);
  });
  test(`signals dialog keyboard reaches reason actions and wraps focus ${colorScheme}`, async () => {
    const app = await launch("/console/signals?status=active", { width: 375, height: 640, colorScheme });
    await app.waitFor("贵州茅台");
    await tabTo(app, "label:新建决策信号");
    await app.keyboard.press("enter");
    await app.waitFor("label:新建决策信号对话框");
    await tabTo(app, "label:信号理由");
    const reason = app.layout("label:信号理由");
    expect(!!reason && !reason.clipped && reason.y >= 0 && reason.y + reason.height <= 640).toBe(true);
    await app.keyboard.press("tab");
    // AppKit follows the compact footer's visual order (Submit above Cancel),
    // while the layout host follows child order. Both actions must be reached
    // once, then wrap inside the dialog and reverse back through both actions.
    const firstAction = keyboardRing(app, "label:取消新建信号") ? "取消新建信号" : "提交新建信号";
    const secondAction = firstAction === "取消新建信号" ? "提交新建信号" : "取消新建信号";
    expect(keyboardRing(app, `label:${firstAction}`)).toBe(true);
    await app.keyboard.press("tab");
    expect(keyboardRing(app, `label:${secondAction}`)).toBe(true);
    await app.keyboard.press("tab");
    expect(keyboardRing(app, "label:新建决策信号对话框 >> role:button[关闭]") || keyboardRing(app, "label:信号市场")).toBe(true);
    expect(keyboardRing(app, "label:新建决策信号")).toBe(false);
    await app.keyboard.press("shift+tab");
    expect(keyboardRing(app, `label:${secondAction}`)).toBe(true);
    await app.keyboard.press("shift+tab");
    expect(keyboardRing(app, `label:${firstAction}`)).toBe(true);
    if (firstAction !== "取消新建信号") await app.keyboard.press("tab");
    expect(keyboardRing(app, "label:取消新建信号")).toBe(true);
    await app.keyboard.press("enter");
    await app.waitFor("label:新建决策信号对话框", { state: "gone" });
    expect(keyboardRing(app, "label:新建决策信号")).toBe(true);
    expect((await snapshot(app)).relative).toBe("/console/signals?status=active");
    expect(app.requests().some(r => r.method === "POST" && r.url.includes("decision-signals"))).toBe(false);
  });
}

test("signals keyboard sheet and nested status dialog restore their surviving triggers", async () => {
  const app = await launch("/console/signals?status=active", { width: 375, height: 640 });
  await app.waitFor("贵州茅台");
  await tabTo(app, "label:查看 600519 信号详情");
  await app.keyboard.press("enter");
  await app.waitFor("label:决策信号详情");
  expect(app.accessibility("label:决策信号详情")?.role).toBe("dialog");
  await tabTo(app, "label:标记已结束");
  await app.keyboard.press("enter");
  await app.waitFor("确认更新信号状态？");
  expect(app.accessibility("role:alertdialog")?.role).toBe("alertdialog");
  await app.keyboard.press("escape");
  await app.waitFor("label:取消状态更新", { state: "gone" });
  await app.keyboard.press("enter");
  expect(app.shows("确认更新信号状态？")).toBe(true);
  await app.keyboard.press("escape");
  await app.waitFor("label:取消状态更新", { state: "gone" });
  await app.keyboard.press("escape");
  await app.waitFor("label:决策信号详情", { state: "gone" });
  await app.keyboard.press("enter");
  expect(app.shows("label:决策信号详情")).toBe(true);
  expect(app.requests().some(r => r.method === "PATCH")).toBe(false);
  expect((await snapshot(app)).relative).toBe("/console/signals?status=active");
});

test("backtest detail announces expanded state and narrow table scroll stays contained", async () => {
  const app = await launch("/console/backtest?tab=evaluation", { width: 375, height: 640 });
  await app.waitFor("历史回测");
  expect(app.accessibility("role:tab[建议后验]")?.selected).toBe(true);
  await app.waitFor("贵州茅台");
  expect(contained(app.layout("label:后验横向滚动"), 375)).toBe(true);
  expect(app.accessibility("label:展开后验明细 101")?.expanded).toBe(false);
  await app.scroll("label:后验横向滚动", 700);
  await tabTo(app, "label:展开后验明细 101");
  await app.keyboard.press("enter");
  expect(app.accessibility("label:收起后验明细 101")?.expanded).toBe(true);
  await app.keyboard.press("enter");
  expect(app.accessibility("label:展开后验明细 101")?.expanded).toBe(false);
});

// Removing route hydration must change the real filtered GET, not just a label.
test("signals deep link restores report AND status plus supported market phase", async () => {
  const app = await launch("/console/decision-signals?source_report_id=17&status=active&market_phase=intraday#list");
  await app.waitFor("贵州茅台");
  const requests = listRequests(app);
  expect(requests.length).toBeGreaterThan(0);
  expect(requests[requests.length - 1].url).toContain("status=active");
  expect(requests[requests.length - 1].url).toContain("source_report_id=17");
  expect(requests[requests.length - 1].url).toContain("market_phase=intraday");
  expect(app.shows("来源报告 #17")).toBe(true);
  expect(app.shows("盘中")).toBe(true);
  expect(app.shows("生效中")).toBe(true);
  const path = (await snapshot(app)).relative;
  app.dispose();
  const refreshed = await launch(path);
  await refreshed.waitFor("贵州茅台");
  expect(listRequests(refreshed)[listRequests(refreshed).length - 1].url).toContain("status=active");
  expect(listRequests(refreshed)[listRequests(refreshed).length - 1].url).toContain("source_report_id=17");
  expect(listRequests(refreshed)[listRequests(refreshed).length - 1].url).toContain("market_phase=intraday");
});

test("signals keyboard select applies immediately with combobox name and expanded state", async () => {
  const app = await launch("/console/signals", { width: 375, height: 640 });
  await app.waitFor("贵州茅台");
  for (const [label, requestFilter] of [
    ["按市场筛选", "market=cn"], ["按操作筛选", "action=buy"],
    ["按状态筛选", "status=active"], ["按来源筛选", "source_type=analysis"],
    ["按市场时段筛选", "market_phase=premarket"],
  ]) {
    const selector = `label:${label}`;
    await tabTo(app, selector);
    expect(app.accessibility(selector)?.role).toBe("combobox");
    expect(app.accessibility(selector)?.expanded).toBe(false);
    await app.keyboard.press("space");
    expect(app.accessibility(selector)?.expanded).toBe(true);
    await app.keyboard.press("down");
    await app.keyboard.press("enter");
    expect(listRequests(app)[listRequests(app).length - 1].url).toContain(requestFilter);
  }
  expect((await snapshot(app)).relative).toBe("/console/signals?market=cn&action=buy&status=active&source_type=analysis&market_phase=premarket");
});

test("signals address back and forward replace applied requests and controls", async () => {
  const app = await launch("/console/signals?status=active&stock_code=600519#list");
  await app.waitFor("贵州茅台");
  await app.host.send("address", { url: "https://app.invalid/console/signals?status=closed&market=hk#list", reason: "back" });
  await app.waitUntil(() => listRequests(app).some(r => r.url.includes("status=closed")));
  expect(listRequests(app)[listRequests(app).length - 1].url).toContain("market=hk");
  await app.host.send("address", { url: "https://app.invalid/console/signals?status=active&stock_code=600519#list", reason: "forward" });
  await app.waitUntil(() => listRequests(app)[listRequests(app).length - 1].url.includes("stock_code=600519"));
  await app.press("label:重置筛选");
  expect((await snapshot(app)).relative).toBe("/console/signals#list");
});

test("signals code Enter emits only whitelisted applied filters, retaining alias/base/hash", async () => {
  const app = await launch("/console/decision-signals?status=active&token=private&note=private#list", { clock: {} });
  await app.waitFor("贵州茅台");
  await app.type("label:按股票代码筛选", "aapl");
  await app.keyboard.press("enter");
  expect((await snapshot(app)).relative).toBe("/console/decision-signals?status=active&stock_code=AAPL#list");
  expect(listRequests(app)[listRequests(app).length - 1].url).toContain("stock_code=AAPL");
});

test("signals code debounce updates applied URL only after the supported delay", async () => {
  const app = await launch("/console/signals?status=active", { clock: {} });
  await app.waitFor("贵州茅台");
  await app.type("label:按股票代码筛选", "aapl");
  await app.clock!.runFor(300);
  expect((await snapshot(app, "draft")).relative).toBe("/console/signals?status=active");
  await app.clock!.runFor(100);
  expect((await snapshot(app, "debounced")).relative).toBe("/console/signals?status=active&stock_code=AAPL");
  expect(listRequests(app)[listRequests(app).length - 1].url).toContain("stock_code=AAPL");
});

test("signals changing a select preserves a pending debounced stock draft", async () => {
  const app = await launch("/console/signals?status=active", { clock: {} });
  await app.waitFor("贵州茅台");
  await app.type("label:按股票代码筛选", "aapl");
  await tabTo(app, "label:按市场筛选");
  await app.keyboard.press("space");
  await app.keyboard.press("down");
  await app.keyboard.press("enter");
  expect((await snapshot(app, "selected")).relative).toBe("/console/signals?market=cn&status=active");
  expect(app.value("label:按股票代码筛选")).toBe("aapl");
  await app.clock!.runFor(400);
  expect((await snapshot(app, "debounced")).relative).toBe("/console/signals?market=cn&status=active&stock_code=AAPL");
  expect(listRequests(app)[listRequests(app).length - 1].url).toContain("stock_code=AAPL");
});

test("signals address navigation cancels stale debounced code", async () => {
  const app = await launch("/console/signals?status=active", { clock: {} });
  await app.waitFor("贵州茅台");
  await app.type("label:按股票代码筛选", "600");
  await app.host.send("address", { url: "https://app.invalid/console/signals?market=us&stock_code=AAPL", reason: "back" });
  await app.clock!.runFor(500);
  expect(app.value("label:按股票代码筛选")).toBe("AAPL");
  expect((await snapshot(app)).relative).toBe("/console/signals?market=us&stock_code=AAPL");
  expect(listRequests(app)[listRequests(app).length - 1].url).toContain("stock_code=AAPL");
});

test("signals invalid duplicate and encoded filters cannot become requests or emitted sensitive state", async () => {
  const app = await launch("/console/signals?status=active&status=closed&market=unknown&stock_code=bad%26note%3Dprivate&action=buy&source_type=bad%ZZ#list");
  await app.waitFor("贵州茅台");
  const url = listRequests(app)[listRequests(app).length - 1].url;
  expect(url).toContain("action=buy");
  expect(url.includes("status=") || url.includes("market=") || url.includes("stock_code=") || url.includes("source_type=")).toBe(false);
  await app.press("label:应用筛选");
  expect((await snapshot(app)).relative).toBe("/console/signals?action=buy#list");
  await app.host.send("address", { url: "https://other.invalid/console/signals?status=closed" });
  expect((await snapshot(app, "external")).relative).toBe("/console/signals?action=buy#list");
});

test("backtest keyboard filter order applies dates and window only on Query", async () => {
  const app = await launch("/console/backtest?tab=evaluation&window=10", { width: 375, height: 640 });
  await app.waitFor("贵州茅台");
  expect(app.accessibility("label:后验筛选窗口")?.role).toBe("combobox");
  await tabTo(app, "label:筛选代码");
  await app.type("label:筛选代码", "600519");
  await app.keyboard.press("tab");
  expect(keyboardRing(app, "label:后验筛选窗口")).toBe(true);
  await app.keyboard.press("space");
  await app.keyboard.press("down");
  await app.keyboard.press("enter");
  await app.keyboard.press("tab");
  expect(keyboardRing(app, "label:后验开始日期")).toBe(true);
  await app.type("label:后验开始日期", "2026-12-01");
  await app.keyboard.press("tab");
  expect(keyboardRing(app, "label:后验结束日期")).toBe(true);
  await app.type("label:后验结束日期", "2026-12-31");
  expect((await snapshot(app, "draft")).relative).toBe("/console/backtest?tab=evaluation&window=10");
  await app.keyboard.press("tab");
  expect(keyboardRing(app, "label:查询后验结果")).toBe(true);
  await app.keyboard.press("enter");
  expect((await snapshot(app, "applied")).relative).toBe("/console/backtest?tab=evaluation&code=600519&window=20&from=2026-12-01&to=2026-12-31");
  const request = resultRequests(app)[resultRequests(app).length - 1].url;
  for (const field of ["code=600519", "eval_window_days=20", "analysis_date_from=2026-12-01", "analysis_date_to=2026-12-31"]) expect(request).toContain(field);
});

test("backtest same-page history replaces drafts, results and window summary, then refreshes", async () => {
  const app = await launch("/console/backtest?tab=evaluation&window=10&from=2026-12-01");
  await app.waitFor("历史回测");
  expect(app.accessibility("role:tab[建议后验]")?.selected).toBe(true);
  await app.waitFor("贵州茅台");
  await app.type("label:后验结束日期", "draft");
  await app.host.send("address", { url: "https://app.invalid/console/backtest?tab=evaluation&window=20&to=2026-12-31", reason: "back" });
  await app.waitUntil(() => resultRequests(app).some(r => r.url.includes("eval_window_days=20")));
  expect(app.value("label:后验开始日期")).toBe("");
  expect(app.value("label:后验结束日期")).toBe("2026-12-31");
  expect(app.requests().some(r => r.url.endsWith("/backtest/performance?eval_window_days=20"))).toBe(true);
  const path = (await snapshot(app)).relative;
  app.dispose();
  const refreshed = await launch(path);
  await refreshed.waitFor("贵州茅台");
  expect(resultRequests(refreshed)[resultRequests(refreshed).length - 1].url).toContain("analysis_date_to=2026-12-31");
});

test("backtest filters stay draft until Enter, reject impossible dates, and reset URL", async () => {
  const app = await launch("/console/backtest?tab=evaluation&window=10#from-results");
  await app.waitFor("历史回测");
  expect(app.accessibility("role:tab[建议后验]")?.selected).toBe(true);
  await app.waitFor("贵州茅台");
  const count = resultRequests(app).length;
  await app.type("label:后验开始日期", "2026-12-01");
  await app.type("label:后验结束日期", "2026-12-31");
  expect(resultRequests(app).length).toBe(count);
  expect((await snapshot(app, "draft")).relative).toBe("/console/backtest?tab=evaluation&window=10#from-results");
  await app.keyboard.press("enter");
  expect((await snapshot(app, "applied")).relative).toBe("/console/backtest?tab=evaluation&window=10&from=2026-12-01&to=2026-12-31#from-results");
  await app.clear("label:后验结束日期");
  await app.type("label:后验结束日期", "2026-12-32");
  await app.keyboard.press("enter");
  expect((await snapshot(app, "invalid")).relative).toBe("/console/backtest?tab=evaluation&window=10&from=2026-12-01&to=2026-12-31#from-results");
  await app.press("label:重置后验筛选");
  expect((await snapshot(app, "reset")).relative).toBe("/console/backtest?tab=evaluation#from-results");
});

test("backtest deep link restores evaluation tab and date-scoped results without date-scoping performance", async () => {
  const app = await launch("/console/backtest?tab=evaluation&code=600519&window=10&from=2026-12-01&to=2026-12-31&phase=intraday");
  await app.waitFor("历史回测");
  // Assert before waiting for evaluation-only content: baseline fails behaviorally.
  expect(app.accessibility("role:tab[建议后验]")?.selected).toBe(true);
  await app.waitFor("贵州茅台");
  const requests = resultRequests(app);
  expect(requests[requests.length - 1].url).toContain("analysis_date_from=2026-12-01");
  expect(requests[requests.length - 1].url).toContain("analysis_date_to=2026-12-31");
  expect(requests[requests.length - 1].url).toContain("eval_window_days=10");
  expect(app.requests().filter(r => r.url.includes("/backtest/performance")).every(r => !r.url.includes("date"))).toBe(true);
  expect(app.shows("日期仅筛选后验结果；整体与个股绩效按评估窗口汇总，不受日期范围限制。")).toBe(true);
});
