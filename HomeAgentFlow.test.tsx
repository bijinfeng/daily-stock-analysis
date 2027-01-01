import { expect, test, type App } from "nsh/test";
import { API, history, launch, quote, responseGate } from "./HomeAgentFlow.support";
import { routes } from "./AgentUiFixes.support";

const INPUT = "label:策略问股输入";
const CONTEXT = "label:首页带入内容";
async function go(app: App, label: string) {
  if (app.shows("label:打开导航")) await app.press("label:打开导航");
  await app.press(`label:${label}`);
}
function noPosts(app: App) {
  expect(app.requests().filter(r => r.method === "POST")).toEqual([]);
}
function noCompletion(app: App) {
  expect(app.texts()).not.toContain("已刷新");
  expect(app.texts()).not.toContain("行情已刷新");
}

// A dropped Home callback would lose the visible context; applying it must still require an explicit send.
test("Home handoff stock is visible without sending and applies only on request", async () => {
  const app = await launch();
  await app.waitFor("贵州茅台");
  await app.press("label:分析 600519");
  await app.waitFor(CONTEXT);
  expect(app.texts(CONTEXT).join(" ")).toContain("600519");
  expect(app.value(INPUT)).toBe("");
  noPosts(app);
  await app.press("label:用首页内容替换当前草稿");
  expect(app.value(INPUT)).toBe("600519");
  noPosts(app);
});

test("Home handoff arbitrary question is exact and stock analysis validation remains separate", async () => {
  const app = await launch();
  const question = "请比较消费与新能源的现金流风险，并说明未来三年的不确定性？";
  await app.type("label:股票代码或名称", question);
  await app.press("label:创建分析");
  await app.waitFor("股票代码格式无效：仅支持字母、数字和 .，最多 16 位");
  noPosts(app);
  await app.press("text:策略问股 >> nth=1");
  await app.waitFor(CONTEXT);
  expect(app.texts(CONTEXT).join(" ")).toContain(question);
  await app.press("label:用首页内容替换当前草稿");
  expect(app.value(INPUT)).toBe(question);
  noPosts(app);
});

test("Home handoff retains edited draft across repeated picks and clears context without clearing draft", async () => {
  const app = await launch();
  await go(app, "策略问股");
  await app.type(INPUT, "保留我的草稿");
  for (let i = 0; i < 2; i++) {
    await go(app, "今日概览");
    await app.waitFor("贵州茅台");
    await app.press("label:分析 600519");
    await app.waitFor(CONTEXT);
    expect(app.value(INPUT)).toBe("保留我的草稿");
  }
  await app.press("label:取消首页带入");
  expect(app.shows(CONTEXT)).toBe(false);
  expect(app.value(INPUT)).toBe("保留我的草稿");
  await go(app, "今日概览");
  await go(app, "策略问股");
  expect(app.shows(CONTEXT)).toBe(false);
  expect(app.value(INPUT)).toBe("保留我的草稿");
  noPosts(app);
});

test("Home handoff preserves active session turns strategy and empty draft until explicit application", async () => {
  const bodies: unknown[] = [];
  const app = await launch({
    [`POST ${API}/api/v1/agent/chat/stream`]: request => {
      bodies.push(JSON.parse(request.body!));
      return { body: { success: true, content: "显式发送的回答", session_id: "sess-1" } };
    },
  });
  await go(app, "策略问股");
  await app.waitFor("茅台趋势分析");
  await app.press("label:打开会话 茅台趋势分析");
  await app.waitFor("原会话回答");
  await go(app, "今日概览");
  await app.waitFor("贵州茅台");
  await app.press("label:分析 600519");
  await app.waitFor(CONTEXT);
  await app.waitFor("原会话回答");
  expect(app.value(INPUT)).toBe("");
  expect(app.texts().join(" ")).toContain("会话 sess-1");
  expect(app.texts().join(" ")).toContain("当前策略：缠论结构");
  noPosts(app);
  await app.press("label:用首页内容替换当前草稿");
  await app.press("label:发送问题");
  await app.waitFor("显式发送的回答");
  expect(bodies).toEqual([{ message: "600519", session_id: "sess-1", skills: ["chan_theory"] }]);
});

test("Home handoff report selection uses result stock rather than a later edited Home input", async () => {
  const app = await launch({
    [`POST ${API}/api/v1/analysis/analyze`]: { body: { status: "completed", record_id: 9, message: "完成", meta: { stock_code: "600519", stock_name: "贵州茅台" } } },
  });
  await app.type("label:股票代码或名称", "600519");
  await app.press("label:创建分析");
  await app.waitFor("分析完成：贵州茅台");
  await app.clear("label:股票代码或名称");
  await app.type("label:股票代码或名称", "AAPL");
  await app.press("label:查看分析报告");
  await app.waitFor(CONTEXT);
  expect(app.texts(CONTEXT).join(" ")).toContain("600519");
  expect(app.requests().filter(r => r.method === "POST").length).toBe(1);
});

test("Home handoff narrow context can be cancelled and draft survives data page switch", async () => {
  const app = await launch({}, 390);
  await app.type("label:股票代码或名称", "AAPL");
  await app.press("text:策略问股");
  await app.waitFor(CONTEXT);
  const frame = app.layout("label:取消首页带入");
  expect(!!frame && !frame.clipped && frame.x >= 0 && frame.x + frame.width <= 390).toBe(true);
  await app.type(INPUT, "窄屏草稿");
  await app.press("label:取消首页带入");
  await go(app, "数据中心");
  await app.waitFor("贵州茅台");
  await go(app, "策略问股");
  expect(app.value(INPUT)).toBe("窄屏草稿");
  expect(app.shows(CONTEXT)).toBe(false);
  noPosts(app);
});

test("Home applied context is not replayed by empty generic entry or browser back forward", async () => {
  const app = await launch();
  await app.waitFor("贵州茅台");
  await app.press("label:分析 600519");
  await app.press("label:用首页内容替换当前草稿");
  await app.clear(INPUT);
  await app.type(INPUT, "已编辑且不应覆盖的草稿");
  await go(app, "今日概览");
  expect(app.value("label:股票代码或名称")).toBe("");
  await app.press("text:策略问股 >> nth=1");
  expect(app.value(INPUT)).toBe("已编辑且不应覆盖的草稿");
  expect(app.shows(CONTEXT)).toBe(false);
  noPosts(app);
  try {
    // Forward is browser-only. Headless still verifies generic-entry semantics above.
    await app.forward();
  } catch (error) {
    expect((error as { code?: string }).code).toBe("ERR_NSH_TEST_UNSUPPORTED");
    console.log("Browser history not exercised on this headless host; run this test with --target web.");
    return;
  }
  await app.back();
  await app.waitFor("快速分析");
  await app.forward();
  await app.waitFor(INPUT);
  expect(app.value(INPUT)).toBe("已编辑且不应覆盖的草稿");
  expect(app.shows(CONTEXT)).toBe(false);
  noPosts(app);
});

test("Home handoff during session load keeps draft and blocks replacement until the session arrives", async () => {
  const session = responseGate({ body: {
    session_id: "sess-1", messages: [{ role: "assistant", content: "延迟的原会话回答" }],
    session_state: { selected_skill_ids: ["chan_theory"] },
  } });
  try {
    const app = await launch({
      [`GET ${API}/api/v1/agent/chat/sessions/sess-1`]: () => session.response,
    });
    await go(app, "策略问股");
    await app.type(INPUT, "加载期间保留的草稿");
    await app.press("label:打开会话 茅台趋势分析");
    await go(app, "今日概览");
    await app.waitFor("贵州茅台");
    await app.press("label:分析 600519");
    await app.waitFor(CONTEXT);
    expect(app.value(INPUT)).toBe("加载期间保留的草稿");
    expect(app.enabled("label:用首页内容替换当前草稿")).toBe(false);
    expect(app.enabled("label:开始新会话")).toBe(false);
    expect(app.enabled("label:发送问题")).toBe(false);
    noPosts(app);
    session.release();
    await app.waitFor("延迟的原会话回答");
    expect(app.value(INPUT)).toBe("加载期间保留的草稿");
    expect(app.enabled("label:开始新会话")).toBe(true);
    noPosts(app);
  } finally {
    session.release();
  }
});

test("Agent retained draft keeps explicit multi-role execution choice across page switches", async () => {
  const bodies: unknown[] = [];
  const app = await launch({
    [`POST ${API}/api/v1/agent/orchestrate`]: request => {
      bodies.push(JSON.parse(request.body!));
      return { body: { synthesis: "仍按多角色执行", rounds: [], session_id: "sess-orchestrate" } };
    },
    [`POST ${API}/api/v1/agent/chat/stream`]: { body: { success: true, content: "错误的执行模式" } },
  });
  await go(app, "策略问股");
  await app.press("label:多角色编排");
  await app.type(INPUT, "我的多角色草稿");
  await go(app, "今日概览");
  await go(app, "策略问股");
  noPosts(app);
  await app.press("label:发送问题");
  await app.waitFor("仍按多角色执行");
  expect(bodies).toEqual([{ message: "我的多角色草稿", skills: ["bull_trend"] }]);
  expect(app.requests().filter(r => r.method === "POST").length).toBe(1);
});

test("Agent pending send survives remount without a second execution or conversation reset", async () => {
  const send = responseGate({ body: { success: true, content: "延迟发送完成", session_id: "sess-delayed" } });
  const bodies: unknown[] = [];
  try {
    const app = await launch({
      [`POST ${API}/api/v1/agent/chat/stream`]: request => {
        bodies.push(JSON.parse(request.body!));
        return send.response;
      },
    });
    await go(app, "策略问股");
    await app.type(INPUT, "显式发送一次");
    await app.press("label:发送问题");
    await go(app, "今日概览");
    await go(app, "策略问股");
    expect(app.enabled("label:发送问题")).toBe(false);
    expect(app.enabled("label:开始新会话")).toBe(false);
    expect(bodies).toEqual([{ message: "显式发送一次", skills: ["bull_trend"] }]);
    expect(app.requests().filter(r => r.method === "POST").length).toBe(1);
    send.release();
    await app.waitFor("延迟发送完成");
    expect(app.texts().join(" ")).toContain("显式发送一次");
    expect(app.texts().join(" ")).toContain("会话 sess-delayed");
    expect(bodies).toEqual([{ message: "显式发送一次", skills: ["bull_trend"] }]);
    expect(app.requests().filter(r => r.method === "POST").length).toBe(1);
  } finally {
    send.release();
  }
});

// The old 300ms timer claims success while these requests are still pending or failed.
test("Shell refresh acknowledges request immediately not completion while pending and after failure", async () => {
  let fail = false;
  const failure = responseGate({ status: 503, body: { message: "刷新行情失败" } });
  try {
    const app = await launch({
      [`GET ${API}/api/v1/stocks/600519/quote`]: () => fail ? failure.response : { body: quote },
    });
    await go(app, "数据中心");
    await app.waitFor("贵州茅台");
    fail = true;
    await app.press("label:刷新数据");
    expect(app.texts()).toContain("已请求刷新");
    // Cross the old 300ms success timer while the HTTP response is explicitly held.
    await app.wait(400);
    noCompletion(app);
    failure.release();
    await app.waitFor("无法加载行情数据");
    expect(app.texts().join(" ")).toContain("刷新行情失败");
    noCompletion(app);
  } finally {
    failure.release();
  }
});

test("Shell refresh repeated concurrent requests keep latest page data and never claim completion", async () => {
  let requests = 0;
  const stale = responseGate({ body: { ...history, data: [{ ...history.data[0], close: 1111 }] } });
  const latest = responseGate({ body: { ...history, data: [{ ...history.data[0], close: 3333 }] } });
  try {
    const app = await launch({
      [`GET ${API}/api/v1/stocks/600519/history?period=daily&days=30`]: () => {
        requests++;
        if (requests === 2) return stale.response;
        if (requests === 3) return latest.response;
        return { body: { ...history, data: [{ ...history.data[0], close: 2222 }] } };
      },
    });
    await go(app, "数据中心");
    await app.waitFor("2,222.00");
    await app.press("label:刷新数据");
    await app.waitUntil(() => requests === 2);
    await app.press("label:刷新数据");
    await app.waitUntil(() => requests === 3);
    noCompletion(app);
    latest.release();
    // A distinct latest value proves the newer request has actually updated the page.
    await app.waitFor("3,333.00");
    expect(app.texts().join(" ")).not.toContain("1,111.00");
    noCompletion(app);
    stale.release();
    // Drain the released response and its UI work, without a wall-clock race window.
    await app.wait(0);
    expect(app.texts().join(" ")).toContain("3,333.00");
    expect(app.texts().join(" ")).not.toContain("1,111.00");
    noCompletion(app);
    noPosts(app);
  } finally {
    stale.release();
    latest.release();
  }
});

test("Shell refresh navigation cannot emit delayed success on the destination page", async () => {
  const app = await launch();
  await app.waitFor("贵州茅台");
  await app.press("label:刷新数据");
  await go(app, "策略问股");
  await app.wait(650);
  noCompletion(app);
  noPosts(app);
});

test("Shell refresh unsupported route explains no dispatch rather than success", async () => {
  const app = await launch();
  await go(app, "策略问股");
  const before = app.requests().length;
  await app.press("label:刷新数据");
  expect(app.texts().join(" ")).toContain("当前页面不支持全局刷新");
  await app.wait(650);
  expect(app.requests().length).toBe(before);
  noCompletion(app);
});

test("Shell refresh Home request failure stays page-visible without a completion toast", async () => {
  let calls = 0;
  const app = await launch({
    [`GET ${API}/api/v1/history?limit=5`]: () => {
      calls++;
      return calls === 1 ? { body: { items: [], total: 0 } } : { error: "fixture offline", delay: 700 };
    },
  });
  await app.waitFor("贵州茅台");
  await app.press("label:刷新数据");
  await app.waitFor("无法加载首页概览");
  noCompletion(app);
});

// A mount-local invalidation tick leaves the remounted history stale after completion.
for (const mode of ["send", "background"] as const) {
  test(`Review ${mode} completion invalidates the currently mounted session history`, async () => {
    const done = responseGate({ body: mode === "send"
      ? { success: true, content: "保留操作完成", session_id: "sess-new" }
      : { run_id: "run-new", session_id: "sess-new", status: "succeeded", content: "保留操作完成" } });
    let completed = false;
    let lists = 0;
    const bodies: unknown[] = [];
    try {
      const app = await launch({
        [`GET ${API}/api/v1/agent/chat/sessions?limit=50`]: () => {
          lists++;
          return { body: { sessions: completed ? [{ session_id: "sess-new", title: "新产生的历史会话", message_count: 2 }] : [] } };
        },
        [`POST ${API}/api/v1/agent/${mode === "send" ? "chat/stream" : "runs"}`]: request => {
          bodies.push(JSON.parse(request.body!));
          return done.response;
        },
      });
      await go(app, "策略问股");
      await app.waitFor("暂无历史会话，发送第一条问题后会出现在这里。");
      await app.type(INPUT, "只执行一次");
      await app.press(`label:${mode === "send" ? "发送问题" : "后台执行"}`);
      await go(app, "今日概览");
      await go(app, "策略问股");
      await app.waitUntil(() => lists === 2);
      await app.waitFor("暂无历史会话，发送第一条问题后会出现在这里。");
      completed = true;
      done.release();
      await app.waitFor("保留操作完成");
      await app.waitFor("label:打开会话 新产生的历史会话");
      expect(lists).toBe(3);
      expect(bodies).toEqual([{ message: "只执行一次", skills: ["bull_trend"] }]);
      expect(app.requests().filter(r => r.method === "POST").length).toBe(1);
    } finally { done.release(); }
  });
}

const OTHER_API = "http://127.0.0.1:18009";
const otherRoutes = Object.fromEntries(Object.entries(routes).map(([key, value]) => [key.replace(API, OTHER_API), value]));
async function switchBackend(app: App) {
  await go(app, "系统设置");
  await app.press("text:服务器连接");
  await app.clear("label:服务端地址");
  await app.type("label:服务端地址", OTHER_API);
  await app.press("label:保存服务器地址");
  await app.waitFor("服务器地址已保存");
  await go(app, "策略问股");
}

// Identity reset must also invalidate callbacks, not only clear the visible composer.
for (const operation of ["load", "send", "background", "delete"] as const) {
  test(`Review backend identity resets workspace and rejects late ${operation} completion`, async () => {
    const old = responseGate({ body: operation === "load"
      ? { session_id: "sess-1", messages: [{ role: "assistant", content: "旧身份响应不得出现" }], session_state: { selected_skill_ids: ["chan_theory"] } }
      : operation === "send" ? { session_id: "sess-1", synthesis: "旧身份响应不得出现", rounds: [] }
      : operation === "background" ? { run_id: "old-run", session_id: "sess-1", status: "succeeded", content: "旧身份响应不得出现" }
      : { deleted: 1 } });
    const next = responseGate({ body: { success: true, content: "新身份发送完成", session_id: "new-identity" } });
    const bodies: unknown[] = [];
    try {
      const app = await launch({
        ...otherRoutes,
        [`GET ${API}/api/v1/agent/chat/sessions/sess-1`]: operation === "load" ? () => old.response : { body: { messages: [{ role: "assistant", content: "旧身份已加载回答" }], session_state: { selected_skill_ids: ["chan_theory"] } } },
        [`POST ${API}/api/v1/agent/orchestrate`]: () => old.response,
        [`POST ${API}/api/v1/agent/runs`]: () => old.response,
        [`DELETE ${API}/api/v1/agent/chat/sessions/sess-1`]: () => old.response,
        [`POST ${OTHER_API}/api/v1/agent/chat/stream`]: request => { bodies.push(JSON.parse(request.body!)); return next.response; },
      });
      await app.waitFor("贵州茅台");
      await app.press("label:分析 600519");
      await app.waitFor("茅台趋势分析");
      await app.type(INPUT, "旧身份草稿");
      await app.press("label:打开会话 茅台趋势分析");
      if (operation !== "load") await app.waitFor("旧身份已加载回答");
      if (operation === "send") {
        await app.press("label:多角色编排");
        await app.press("label:发送问题");
      } else if (operation === "background") {
        await app.press("label:后台执行");
      } else if (operation === "delete") {
        await app.press("label:删除会话 茅台趋势分析");
        await app.press("label:确认删除会话");
        if (app.shows("label:取消删除会话")) await app.press("label:取消删除会话");
      }
      await switchBackend(app);
      expect(app.value(INPUT)).toBe("");
      expect(app.shows(CONTEXT)).toBe(false);
      expect(app.texts().join(" ")).not.toContain("会话 sess-1");
      expect(app.texts().join(" ")).not.toContain("旧身份已加载回答");
      expect(app.enabled("label:开始新会话")).toBe(true);
      await app.type(INPUT, "新身份明确发送");
      await app.press("label:发送问题");
      await app.waitUntil(() => bodies.length === 1);
      expect(bodies).toEqual([{ message: "新身份明确发送", skills: ["bull_trend"] }]);
      old.release();
      await app.wait(0);
      expect(app.texts().join(" ")).not.toContain("旧身份响应不得出现");
      expect(app.texts().join(" ")).not.toContain("会话已删除");
      expect(app.texts().join(" ")).not.toContain("会话 sess-1");
      expect(app.enabled("label:开始新会话")).toBe(false);
      expect(app.enabled("label:发送问题")).toBe(false);
      next.release();
      await app.waitFor("新身份发送完成");
      expect(app.texts().join(" ")).toContain("会话 new-identity");
      expect(app.requests().filter(r => r.method === "POST" && r.url.startsWith(OTHER_API)).length).toBe(1);
    } finally { old.release(); next.release(); }
  });
}

test("Review late strategy deletion cannot clear explicitly selected strategy on a new backend", async () => {
  const deletion = responseGate({ body: { deleted: 1 } });
  const bodies: unknown[] = [];
  const strategies = { body: {
    strategies: [
      { id: "bull_trend", name: "趋势多头", source: "builtin" },
      { id: "shared-custom", name: "同名自定义策略", source: "custom" },
    ],
    default_strategy_id: "bull_trend",
  } };
  try {
    const app = await launch({
      ...otherRoutes,
      [`GET ${API}/api/v1/agent/strategies`]: strategies,
      [`GET ${OTHER_API}/api/v1/agent/strategies`]: strategies,
      [`DELETE ${API}/api/v1/agent/strategies/shared-custom`]: () => deletion.response,
      [`POST ${OTHER_API}/api/v1/agent/chat/stream`]: request => {
        bodies.push(JSON.parse(request.body!));
        return { body: { success: true, content: "新后端按所选策略回答" } };
      },
    });
    await go(app, "策略问股");
    await app.waitFor("label:选择策略 同名自定义策略");
    await app.press("label:选择策略 同名自定义策略");
    await app.press("label:删除策略 同名自定义策略");
    await app.press("label:确认删除策略");
    await app.waitUntil(() => app.requests().some(r => r.method === "DELETE"));
    if (app.shows("label:取消删除策略")) await app.press("label:取消删除策略");
    await switchBackend(app);
    await app.waitFor("label:选择策略 同名自定义策略");
    await app.press("label:选择策略 同名自定义策略");
    expect(app.texts().join(" ")).toContain("当前策略：同名自定义策略");
    noPosts(app);
    expect(app.requests().filter(r => r.method === "DELETE").map(r => r.url)).toEqual([`${API}/api/v1/agent/strategies/shared-custom`]);
    deletion.release();
    await app.wait(0);
    await app.type(INPUT, "新后端明确发送");
    await app.press("label:发送问题");
    await app.waitFor("新后端按所选策略回答");
    expect(bodies).toEqual([{ message: "新后端明确发送", skills: ["shared-custom"] }]);
    expect(app.texts().join(" ")).toContain("当前策略：同名自定义策略");
    expect(app.texts().join(" ")).not.toContain("策略已删除");
    expect(app.requests().filter(r => r.method === "POST").length).toBe(1);
  } finally { deletion.release(); }
});

for (const failed of [false, true]) {
  test(`Review held deletion serializes conversation after dismiss and remount ${failed ? "failure" : "success"}`, async () => {
    const deletion = responseGate(failed ? { status: 500, body: { message: "保留会话删除失败" } } : { body: { deleted: 1 } });
    try {
      const app = await launch({ [`DELETE ${API}/api/v1/agent/chat/sessions/sess-1`]: () => deletion.response });
      await go(app, "策略问股");
      await app.waitFor("茅台趋势分析");
      await app.press("label:打开会话 茅台趋势分析");
      await app.waitFor("原会话回答");
      await app.type(INPUT, "删除期间保留草稿");
      await app.press("label:删除会话 茅台趋势分析");
      await app.press("label:确认删除会话");
      if (app.shows("label:取消删除会话")) await app.press("label:取消删除会话");
      await go(app, "今日概览");
      await app.waitFor("贵州茅台");
      await app.press("label:分析 600519");
      await app.waitFor(CONTEXT);
      expect(app.enabled("label:发送问题")).toBe(false);
      expect(app.enabled("label:后台执行")).toBe(false);
      expect(app.enabled("label:开始新会话")).toBe(false);
      expect(app.enabled("label:用首页内容替换当前草稿")).toBe(false);
      for (const control of ["发送问题", "开始新会话", "用首页内容替换当前草稿"]) {
        // nsh/test rejects disabled presses instead of silently ignoring them.
        let blocked = false;
        try { await app.press(`label:${control}`); }
        catch (error) { blocked = String(error).includes("is disabled"); }
        expect(blocked).toBe(true);
      }
      expect(app.value(INPUT)).toBe("删除期间保留草稿");
      noPosts(app);
      expect(app.requests().filter(r => r.method === "DELETE").map(r => r.url)).toEqual([`${API}/api/v1/agent/chat/sessions/sess-1`]);
      deletion.release();
      await app.waitFor(failed ? "删除会话失败" : "会话已删除");
      expect(app.enabled("label:开始新会话")).toBe(true);
      if (failed) {
        expect(app.value(INPUT)).toBe("删除期间保留草稿");
        expect(app.texts().join(" ")).toContain("会话 sess-1");
        expect(app.texts().join(" ")).toContain("原会话回答");
      } else {
        expect(app.value(INPUT)).toBe("");
        expect(app.texts().join(" ")).not.toContain("会话 sess-1");
        expect(app.texts().join(" ")).not.toContain("原会话回答");
      }
      noPosts(app);
    } finally { deletion.release(); }
  });
}

for (const failed of [false, true]) {
  test(`Review old refresh ${failed ? "failure" : "success"} cannot mutate data page after away and back`, async () => {
    let calls = 0;
    const stale = responseGate(failed ? { status: 503, body: { message: "旧刷新失败" } } : { body: { ...history, data: [{ ...history.data[0], close: 1111 }] } });
    try {
      const app = await launch({
        [`GET ${API}/api/v1/stocks/600519/history?period=daily&days=30`]: () => {
          calls++;
          return calls === 2 ? stale.response : { body: { ...history, data: [{ ...history.data[0], close: calls === 1 ? 2222 : 3333 }] } };
        },
      });
      await go(app, "数据中心");
      await app.waitFor("2,222.00");
      await app.press("label:刷新数据");
      await app.waitUntil(() => calls === 2);
      await go(app, "策略问股");
      await go(app, "数据中心");
      await app.waitFor("3,333.00");
      stale.release();
      await app.wait(0);
      expect(app.texts().join(" ")).toContain("3,333.00");
      expect(app.texts().join(" ")).not.toContain("1,111.00");
      expect(app.texts().join(" ")).not.toContain("旧刷新失败");
      noCompletion(app);
      noPosts(app);
    } finally { stale.release(); }
  });
}

// Auth reset is separate from backend configuration: same server, different login lifetime.
test("Review logout relogin clears retained context session and ignores old send finally", async () => {
  let loggedIn = true;
  const auth = () => ({ authEnabled: true, loggedIn, passwordSet: true, passwordChangeable: true, setupState: "enabled" });
  const old = responseGate({ body: { synthesis: "退出前的延迟回答", rounds: [], session_id: "sess-1" } });
  const next = responseGate({ body: { success: true, content: "重登后的回答", session_id: "relogin-new" } });
  const bodies: unknown[] = [];
  try {
    const app = await launch({
      [`GET ${API}/api/v1/auth/status`]: () => ({ body: auth() }),
      [`GET ${API}/api/auth/status`]: () => ({ body: auth() }),
      [`POST ${API}/api/v1/auth/logout`]: () => { loggedIn = false; return { body: { ok: true } }; },
      [`POST ${API}/api/auth/login`]: () => { loggedIn = true; return { body: { ok: true, authEnabled: true } }; },
      [`POST ${API}/api/v1/agent/orchestrate`]: () => old.response,
      [`POST ${API}/api/v1/agent/chat/stream`]: request => { bodies.push(JSON.parse(request.body!)); return next.response; },
    });
    await app.waitFor("贵州茅台");
    await app.press("label:分析 600519");
    await app.waitFor("茅台趋势分析");
    await app.press("label:打开会话 茅台趋势分析");
    await app.waitFor("原会话回答");
    await app.press("label:多角色编排");
    await app.type(INPUT, "登出前问题");
    await app.press("label:发送问题");
    await app.press("label:退出登录");
    await app.press("label:确认退出登录");
    await app.waitFor("输入管理员密码");
    await app.type("label:管理员密码", "fixture-only-password");
    await app.press("label:登录");
    await app.waitFor("快速分析");
    await go(app, "策略问股");
    expect(app.value(INPUT)).toBe("");
    expect(app.shows(CONTEXT)).toBe(false);
    expect(app.texts().join(" ")).not.toContain("原会话回答");
    expect(app.enabled("label:开始新会话")).toBe(true);
    await app.type(INPUT, "重登明确发送");
    await app.press("label:发送问题");
    await app.waitUntil(() => bodies.length === 1);
    expect(bodies).toEqual([{ message: "重登明确发送", skills: ["bull_trend"] }]);
    old.release();
    await app.wait(0);
    expect(app.texts().join(" ")).not.toContain("退出前的延迟回答");
    expect(app.enabled("label:开始新会话")).toBe(false);
    next.release();
    await app.waitFor("重登后的回答");
  } finally { old.release(); next.release(); }
});
