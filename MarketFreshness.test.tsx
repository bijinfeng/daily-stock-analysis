import { expect, test, type App } from "nsh/test";
import { API, fresh, old, quote, history, launch, responseGate } from "./MarketFreshness.support";
import { captureVisual } from "./VisualTestCapture";

const quoteUrl = `GET ${API}/api/v1/stocks/600519/quote`;
const historyUrl = `GET ${API}/api/v1/stocks/600519/history?period=daily&days=30`;
const text = (app: App) => app.texts().join(" ");
async function data(app: App) {
  await app.press("label:数据中心");
  await app.waitFor("text:历史日线");
}

// Removing provenance or conflating independently acquired quote/history fails this test.
test("Data preserves stale prices with independent acquisition provenance and actual history range", async () => {
  const app = await launch();
  await data(app);
  expect(text(app)).toContain("报价 · 采集未超时");
  expect(text(app)).toContain("日线 · 数据陈旧");
  expect(text(app)).toContain("来源 tencent · 直取");
  expect(text(app)).toContain("来源 legacy-feed · 本地缓存回退");
  expect(text(app)).toContain("采集于 2026-12-30 10:00:00 UTC");
  expect(text(app)).toContain("响应时 age 12 秒 / 上限 60 秒");
  expect(text(app)).toContain("响应时 age 90000 秒 / 上限 86400 秒");
  expect(text(app)).toContain("实际区间 2026-12-24 ~ 2026-12-25");
  expect(app.texts()).toContain("2 条记录");
  expect(text(app)).toContain("1,728.00");
  expect(text(app)).toContain("1,746.50");
});

// A provider as-of time must never stand in for missing/invalid acquisition evidence.
for (const [name, freshness] of [
  ["missing", undefined],
  ["null time", { ...fresh, fetched_at: null }],
  ["zero time", { ...fresh, fetched_at: 0 }],
  ["negative time", { ...fresh, fetched_at: -1 }],
  ["future time", { ...fresh, fetched_at: 999999999999 }],
  ["null age", { ...fresh, age_seconds: null }],
  ["negative age", { ...fresh, age_seconds: -1 }],
  ["invalid max age", { ...fresh, max_age_seconds: -1 }],
] as const) {
  test(`Data ${name} acquisition is unknown despite provider update_time`, async () => {
    const app = await launch({ [quoteUrl]: { body: { ...quote, freshness } } });
    await data(app);
    expect(text(app)).toContain("报价 · 采集时间未知");
    expect(text(app)).not.toContain("报价 · 采集未超时");
    expect(text(app)).toContain("2026-12-30 15:00:00");
    expect(text(app)).toContain("1,728.00");
  });
}
for (const [name, freshness] of [
  ["explicit stale flag", { ...fresh, stale: true }],
  ["over threshold even with false flag", { ...fresh, age_seconds: 61 }],
] as const) {
  test(`Data honors ${name}`, async () => {
    const app = await launch({ [quoteUrl]: { body: { ...quote, freshness } } });
    await data(app);
    expect(text(app)).toContain("报价 · 数据陈旧");
    expect(text(app)).not.toContain("报价 · 采集未超时");
  });
}

test("Data refresh changes source freshness and cache without retaining old provenance", async () => {
  let refreshed = false;
  const app = await launch({ [quoteUrl]: () => ({ body: { ...quote, freshness: refreshed ? { ...old, source: "new-feed", cache: "memory" } : fresh } }) });
  await data(app);
  expect(text(app)).toContain("报价 · 采集未超时");
  refreshed = true;
  await app.press("label:刷新行情");
  await app.waitFor("text:报价 · 数据陈旧");
  expect(text(app)).toContain("来源 new-feed · 内存缓存");
  expect(text(app)).not.toContain("来源 tencent · 直取");
});

test("Data code and range changes cannot inherit a delayed old response", async () => {
  let pending = false;
  const gate = responseGate({ body: { ...history, freshness: { ...old, source: "delayed-old" } } });
  try {
    const app = await launch({
      [historyUrl]: () => pending ? gate.response : { body: history },
      [`GET ${API}/api/v1/stocks/AAPL/quote`]: { body: { ...quote, stock_code: "AAPL", stock_name: "Apple", freshness: { ...fresh, source: "apple-feed" } } },
      [`GET ${API}/api/v1/stocks/AAPL/history?period=daily&days=30`]: { body: { ...history, stock_code: "AAPL", freshness: { ...fresh, source: "apple-history" } } },
      [`GET ${API}/api/v1/stocks/AAPL/history?period=daily&days=7`]: { body: { ...history, stock_code: "AAPL", data: [history.data[0]], freshness: { ...old, source: "week-history" } } },
    });
    await data(app);
    pending = true;
    const before = app.requests().length;
    await app.press("label:刷新行情");
    await app.waitUntil(() => app.requests().length > before);
    await app.press("label:快捷查询 AAPL");
    await app.waitFor("text:来源 apple-feed · 直取");
    await app.press("label:历史区间");
    await app.press("近 7 日");
    await app.waitFor("text:来源 week-history · 本地缓存回退");
    gate.release();
    await app.wait(0);
    expect(text(app)).toContain("当前查询：AAPL · 近 7 个交易日");
    expect(text(app)).toContain("来源 apple-feed · 直取");
    expect(text(app)).toContain("实际区间 2026-12-25 ~ 2026-12-25");
    expect(app.texts()).toContain("1 条记录");
    expect(text(app)).not.toContain("delayed-old");
  } finally { gate.release(); }
});

test("Data keeps a successful quote and provenance when history is empty", async () => {
  const app = await launch({ [historyUrl]: { body: { ...history, data: [] } } });
  await app.press("label:数据中心");
  await app.waitFor("text:该股票暂无历史日线");
  expect(text(app)).toContain("1,728.00");
  expect(text(app)).toContain("报价 · 采集未超时");
  expect(text(app)).toContain("日线 · 数据陈旧");
  expect(text(app)).not.toContain("实际区间 2026");
});

test("Data failure is an error not unknown data and retry recovers", async () => {
  let fail = true;
  const app = await launch({ [quoteUrl]: () => fail ? { error: "fixture offline" } : { body: quote } });
  await app.press("label:数据中心");
  await app.waitFor("text:无法加载行情数据");
  expect(text(app)).not.toContain("报价 · 采集未超时");
  fail = false;
  await app.press("label:重试");
  await app.waitFor("text:报价 · 采集未超时");
  expect(text(app)).not.toContain("无法加载行情数据");
});

for (const partial of [false, true]) {
  test(`Home ${partial ? "partial" : "all"} quote failures stay honest with per-code retry recovery`, async () => {
    let fail = true;
    const app = await launch({
      [`GET ${API}/api/v1/stocks/watchlist`]: { body: { stock_codes: ["600519", "AAPL"] } },
      [quoteUrl]: () => fail ? { status: 503, body: { message: "行情请求失败" } } : { body: quote },
      [`GET ${API}/api/v1/stocks/AAPL/quote`]: () => (!partial && fail) ? { error: "fixture offline" } : { body: { ...quote, stock_code: "AAPL", freshness: old } },
    });
    await app.waitFor("text:快速分析");
    await app.waitUntil(() => !app.shows("text:正在加载自选行情"));
    expect(text(app)).toContain("无法加载自选行情");
    expect(text(app)).toContain("行情获取失败");
    expect(text(app)).not.toContain("暂无行情数据");
    expect(text(app)).not.toContain("暂无行情");
    if (partial) {
      expect(text(app)).toContain("AAPL · 数据陈旧");
      expect(text(app)).toContain("来源 legacy-feed · 本地缓存回退");
      expect(text(app)).toContain("1,728.00");
    }
    fail = false;
    await app.press("label:重试 600519 行情");
    await app.waitFor("text:600519 · 采集未超时");
    expect(text(app)).not.toContain("行情获取失败");
    expect(text(app)).not.toContain("无法加载自选行情");
  });
}

test("Home missing freshness is unknown in overview and watchlist", async () => {
  const app = await launch({ [quoteUrl]: { body: { ...quote, freshness: undefined } } });
  await app.waitFor("text:快速分析");
  await app.waitUntil(() => !app.shows("text:正在加载自选行情"));
  expect(text(app)).toContain("报价 · 采集时间未知");
  expect(text(app)).toContain("600519 · 采集时间未知");
  expect(text(app)).not.toContain("采集未超时");
});

for (const scheme of ["light", "dark"] as const) {
  for (const width of [1280, 960]) {
    test(`render freshness ${scheme} ${width}`, async () => {
      const app = await launch({}, scheme);
      await data(app);
      await app.setViewport(width, width === 960 ? 640 : 820);
      for (const target of ["报价 · 采集未超时", "来源 tencent · 直取", "日线 · 数据陈旧", "实际区间 2026-12-24 ~ 2026-12-25"]) {
        const frame = app.layout(`text:${target}`);
        expect(frame).not.toBe(null);
        expect((frame?.x ?? Infinity) + (frame?.width ?? Infinity)).toBeLessThanOrEqual(width);
      }
      await captureVisual(app, `/private/tmp/market-freshness-renders/data-${scheme}-${width}.png`);
      if (width === 960) {
        await app.scroll("text:历史日线", 220);
        for (const target of ["日线 · 数据陈旧", "来源 legacy-feed · 本地缓存回退", "实际区间 2026-12-24 ~ 2026-12-25"]) {
          expect(app.layout(`text:${target}`)?.clipped).toBe(false);
        }
        await captureVisual(app, `/private/tmp/market-freshness-renders/history-${scheme}-${width}.png`);
      }
      if (app.shows("label:打开导航")) await app.press("label:打开导航");
      await app.press("label:今日概览");
      await app.waitFor("text:600519 · 采集未超时");
      await app.scroll("text:市场概览", 1000);
      await captureVisual(app, `/private/tmp/market-freshness-renders/home-${scheme}-${width}.png`);
    }, 60000);
  }
}
