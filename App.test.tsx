import { expect, open, test, type StubResponse } from "nsh/test";
import { ApiError, apiBase, errorMessage, isNetworkFailure } from "./src/api";
import { fmtDateTime, fmtMoney, fmtQty, fmtSigned, pnlTone } from "./src/format";
import { formatUpdateProgress, updateProgressPercent } from "./src/updater";
import { titleBarPadding } from "./src/titlebar";
import {
  SERVER_BASE_KEY,
  clearServerOverride,
  normalizeServerBase,
  setServerOverride,
  validateServerBase,
} from "./src/server-config";
import {
  embeddedServerError,
  embeddedServerStatus,
  embeddedServerSupported,
  embeddedServerUrl,
  resetEmbeddedServerState,
  retryEmbeddedServer,
  setEmbeddedServerAdapter,
  startEmbeddedServer,
} from "./src/embedded-server";

const API = "http://127.0.0.1:8000";

test("formats timestamps in the local timezone", () => {
  const local = new Date("2026-12-30T12:56:00Z");
  const pad = (n: number) => String(n).padStart(2, "0");
  const expected = `${local.getFullYear()}-${pad(local.getMonth() + 1)}-${pad(local.getDate())} ${pad(local.getHours())}:${pad(local.getMinutes())}:00`;
  expect(fmtDateTime("2026-12-30T12:56:00Z")).toBe(expected);
  // Offset suffix is parsed as an instant and converted to local time.
  expect(fmtDateTime("2026-12-30T20:56:00+08:00")).toBe(expected);
  expect(fmtDateTime("2026-12-30T20:56:00+0800")).toBe(expected);
  // No suffix means naive UTC (backend tasks/signals/alerts/agent activity).
  expect(fmtDateTime("2026-12-30T12:56:00")).toBe(expected);
  expect(fmtDateTime("2026-12-30 12:56:00.123456")).toBe(expected);
  // Invalid input degrades to a placeholder instead of leaking raw text.
  expect(fmtDateTime("not-a-timestamp")).toBe("—");
  expect(fmtDateTime("")).toBe("—");
  expect(fmtDateTime("2026-12-30")).toBe("2026-12-30");
});

test("formats money, quantity and PnL with one convention", () => {
  expect(fmtMoney(192800)).toBe("192,800.00");
  expect(fmtMoney(-1234.5)).toBe("-1,234.50");
  expect(fmtMoney(null)).toBe("—");
  expect(fmtSigned(8745)).toBe("+8,745.00");
  expect(fmtSigned(-8745)).toBe("-8,745.00");
  expect(fmtSigned(0)).toBe("0.00");
  expect(fmtQty(1500)).toBe("1,500");
  expect(fmtQty(12.5)).toBe("12.5");
  expect(pnlTone(1)).toBe("up");
  expect(pnlTone(-1)).toBe("down");
  expect(pnlTone(0)).toBe("flat");
});

test("maps backend English errors to readable Chinese", () => {
  expect(errorMessage(new Error("password must be at least 6 characters"))).toBe("密码至少 6 位");
  expect(errorMessage(new Error("invalid stock code"))).toBe("股票代码格式无效，请输入如 600519 的代码");
  expect(errorMessage(new Error("something exploded"))).toBe("操作失败，请稍后重试");
  expect(errorMessage(new Error("已有中文错误"))).toBe("已有中文错误");
  const proxy = new ApiError(502, "proxy_error", "connect ECONNREFUSED 127.0.0.1:18000");
  expect(isNetworkFailure(proxy)).toBe(true);
  expect(errorMessage(proxy)).toMatch(/^无法连接到服务端 /);
  expect(isNetworkFailure(new ApiError(503, "service_unavailable", "down"))).toBe(false);
  expect(isNetworkFailure(new ApiError(504, "gateway_timeout", "timeout"))).toBe(true);
  expect(isNetworkFailure(new ApiError(404, "not_found", "missing"))).toBe(false);
  const notFound = new ApiError(404, "not_found", "missing");
  expect(errorMessage(notFound)).toBe("操作失败，请稍后重试");
  expect(errorMessage(notFound)).not.toContain("not_found");
});

const quote = {
  stock_code: "600519",
  stock_name: "贵州茅台",
  current_price: 1728,
  change: -18.5,
  change_percent: -1.06,
  open: 1750,
  high: 1760,
  low: 1720,
  prev_close: 1746.5,
  volume: 123456,
  amount: 213456789,
  update_time: "2026-12-28 15:00:00",
};

const history = {
  stock_code: "600519",
  stock_name: "贵州茅台",
  period: "daily",
  price_adjustment: "qfq",
  ohlc_synthesized: false,
  data: [
    {
      date: "2026-12-25",
      open: 1740,
      high: 1750,
      low: 1720,
      close: 1728,
      volume: 123456,
      amount: 213456789,
      change_percent: -1.06,
    },
    {
      date: "2026-12-24",
      open: 1760,
      high: 1770,
      low: 1740,
      close: 1746.5,
      volume: 100000,
      amount: 180000000,
      change_percent: 0.85,
    },
  ],
};

function dataRoutes(overrides: Record<string, unknown> = {}) {
  return {
    [`GET ${API}/api/v1/stocks/600519/quote`]: { body: quote },
    [`GET ${API}/api/v1/stocks/600519/history?period=daily&days=30`]: { body: history },
    [`GET ${API}/api/v1/stocks/600519/history?period=daily&days=90`]: { body: history },
    ...overrides,
  };
}

function homeRoutes(overrides: Record<string, unknown> = {}) {
  return {
    [`GET ${API}/api/v1/history?limit=5`]: {
      body: {
        total: 1,
        page: 1,
        limit: 5,
        items: [
          {
            id: 1,
            query_id: "q-home",
            stock_code: "600519",
            stock_name: "贵州茅台",
            report_type: "detailed",
            sentiment_score: 75,
            operation_advice: "买入",
            analysis_summary: "趋势向好",
            created_at: "2026-12-30T10:00:00",
          },
        ],
      },
    },
    [`GET ${API}/api/v1/stocks/watchlist`]: {
      body: { stock_codes: ["600519"], message: "当前自选 1 只股票" },
    },
    [`GET ${API}/api/v1/stocks/600519/quote`]: { body: quote },
    [`GET ${API}/api/v1/alerts/rules?page_size=100`]: {
      body: { items: [alertRule], total: 1, page: 1, page_size: 100 },
    },
    [`GET ${API}/api/health`]: {
      body: { status: "ok", timestamp: "2026-12-30T10:00:00Z", version: "0.1.0", uptimeSeconds: 3600 },
    },
    [`GET ${API}/api/v1/plugins`]: {
      body: {
        statuses: [
          {
            id: "market.tencent",
            name: "腾讯行情",
            version: "0.1.0",
            state: "running",
            enabled: true,
            capabilities: [],
            requires: [],
            provides: ["market.provider"],
            providers: ["quote", "history"],
          },
        ],
        startup_order: [],
      },
    },
    ...overrides,
  };
}

test("renders the decision workspace shell on desktop", async () => {
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    network: homeRoutes(),
  });
  await app.waitFor("贵州茅台");
  expect(app.texts()).toContain("今日概览");
  expect(app.texts()).toContain("需要处理");
  expect(app.texts()).toContain("市场概览");
  expect(app.texts()).toContain("重点自选");
  expect(app.texts()).toContain("快速分析");
  expect(app.texts()).toContain("数据源健康度");
  await app.waitFor("75 分");
});

test("loads quotes for every watchlist symbol and retries failures", async () => {
  const second = {
    ...quote,
    stock_code: "600036",
    stock_name: "招商银行",
    current_price: 36.5,
    change_percent: 1.2,
  };
  let retries = 0;
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    network: homeRoutes({
      [`GET ${API}/api/v1/stocks/watchlist`]: {
        body: { stock_codes: ["600519", "600036", "000001"], message: "当前自选 3 只股票" },
      },
      [`GET ${API}/api/v1/stocks/600036/quote`]: { body: second },
      [`GET ${API}/api/v1/stocks/000001/quote`]: () => {
        retries += 1;
        return { status: 500, body: { error: "quote_unavailable" } };
      },
    }),
  });
  await app.waitFor("重点自选");
  await app.waitFor("36.50");
  await app.waitFor("text:行情获取失败");
  const text = app.texts().join(" ").replace(/\s+/g, " ");
  expect(text).toContain("1,728.00");
  expect(text).toContain("36.50");
  expect(text).toContain("000001");
  expect(text).toContain("行情获取失败");
  expect(text).not.toContain("暂无行情");
  expect(text).not.toContain("还没有自选股票");
  const attemptsBeforeRetry = retries;
  expect(attemptsBeforeRetry).toBeGreaterThan(0);
  await app.press("label:重试 000001 行情");
  await app.waitUntil(() => retries > attemptsBeforeRetry);
  await app.waitFor("text:行情获取失败");
  const retriedText = app.texts().join(" ").replace(/\s+/g, " ");
  expect(retriedText).toContain("1,728.00");
  expect(retriedText).toContain("36.50");
  expect(retriedText).toContain("行情获取失败");
  expect(retriedText).not.toContain("暂无行情");
  expect(retriedText).not.toContain("还没有自选股票");
});

test("quick analysis calls the real analyze API and refreshes recent analyses", async () => {
  let posted: Record<string, unknown> | null = null;
  let historyCalls = 0;
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    network: homeRoutes({
      [`GET ${API}/api/v1/history?limit=5`]: () => {
        historyCalls += 1;
        return {
          body: {
            total: 1,
            page: 1,
            limit: 5,
            items: [
              {
                id: 1,
                query_id: "q-home",
                stock_code: "600519",
                stock_name: "贵州茅台",
                report_type: "detailed",
                sentiment_score: 75,
                operation_advice: "买入",
                analysis_summary: "趋势向好",
                created_at: "2026-12-30T10:00:00",
              },
            ],
          },
        };
      },
      [`POST ${API}/api/v1/analysis/analyze`]: (request: { body: string }) => {
        posted = JSON.parse(request.body);
        return {
          body: {
            status: "completed",
            record_id: 9,
            message: "分析完成，共 1 条",
            meta: { stock_code: "600519", stock_name: "贵州茅台" },
            summary: { sentiment_score: 78, operation_advice: "买入" },
          },
        };
      },
    }),
  });
  await app.waitFor("贵州茅台");
  await app.type("label:股票代码或名称", "600519");
  await app.press("创建分析");
  await app.waitFor("分析完成：贵州茅台");
  expect((posted as Record<string, unknown> | null)?.stock_code).toBe("600519");
  expect(historyCalls).toBeGreaterThanOrEqual(2);
});

test("switches pages from the sidebar", async () => {
  const app = await open("./App.tsx", { width: 1440, height: 900 });
  await app.press("label:真实持仓");
  await app.waitFor("账户、交易流水、FIFO 成本、风险与券商 CSV 导入。");
  expect(app.texts()).toContain("真实持仓");
  await app.press("今日概览");
  await app.waitFor("市场概览");
});

test("switches appearance from the top bar", async () => {
  const app = await open("./App.tsx", { width: 1440, height: 900 });
  await app.press("label:深色");
  await app.waitFor("深色");
  expect(app.texts()).not.toContain("示例数据");
});

test("switches workspace tabs", async () => {
  const app = await open("./App.tsx", { width: 1440, height: 900 });
  await app.press("role:tab[决策信号]");
  await app.waitFor("自选关注");
  await app.press("role:tab[分析任务]");
  await app.waitFor("跟踪分析任务进度、查看历史报告，并可触发市场复盘。");
  await app.press("role:tab[概览]");
  await app.waitFor("重点自选");
});

test("validates stock codes before creating a home analysis", async () => {
  let calls = 0;
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    network: homeRoutes({
      [`POST ${API}/api/v1/analysis/analyze`]: () => {
        calls += 1;
        return { body: { query_id: "q-1", message: "ok" } };
      },
    }),
  });
  await app.type("label:股票代码或名称", "12345!!");
  await app.press("label:创建分析");
  await app.waitFor("股票代码格式无效：仅支持字母、数字和 .，最多 16 位");
  expect(calls).toBe(0);
});

test("opens the navigation sheet in a narrow window", async () => {
  const app = await open("./App.tsx", { width: 960, height: 720 });
  await app.press("label:打开导航");
  await app.waitFor("导航");
  await app.waitFor("关闭导航");
  await app.press("label:真实持仓");
  await app.waitFor("账户、交易流水、FIFO 成本、风险与券商 CSV 导入。");
  expect(app.texts()).toContain("真实持仓");
});

test("reads the native contract version from Rust", async () => {
  const app = await open("./App.tsx", { width: 1440, height: 900, network: homeRoutes() });
  expect(app.texts()).toContain("服务版本 0.1.0");
});

test("loads quote and history in the data center", async () => {
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    network: dataRoutes(),
  });
  await app.press("label:数据中心");
  await app.waitFor("贵州茅台");
  expect(app.texts()).toContain("1,728.00");
  expect(app.texts()).toContain("2 条记录");
  // Negative percentage keeps its minus sign and uses the down colour.
  expect(app.texts()).toContain("-1.06%");
  expect(app.texts()).toContain("-18.50");
  expect(app.texts()).toContain("2026-12-25");
});

test("shows a loading state while the data center request is pending", async () => {
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    network: dataRoutes({
      [`GET ${API}/api/v1/stocks/600519/quote`]: { body: quote, delay: 1500 },
      [`GET ${API}/api/v1/stocks/600519/history?period=daily&days=30`]: {
        body: history,
        delay: 1500,
      },
    }),
  });
  await app.press("label:数据中心");
  await app.waitFor("label:正在加载行情");
  await app.waitFor("贵州茅台");
  expect(app.texts()).toContain("1,728.00");
});

test("shows an error state and retries the data center request", async () => {
  let failures = 1;
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    network: {
      [`GET ${API}/api/v1/stocks/600519/quote`]: () => {
        if (failures > 0) {
          failures -= 1;
          return {
            status: 503,
            body: { error: "no_provider", message: "暂无可用的行情数据源" },
          };
        }
        return { body: quote };
      },
      [`GET ${API}/api/v1/stocks/600519/history?period=daily&days=30`]: { body: history },
    },
  });
  await app.press("label:数据中心");
  await app.waitFor("无法加载行情数据");
  expect(app.texts()).toContain("暂无可用的行情数据源");
  await app.press("重试");
  await app.waitFor("贵州茅台");
  expect(app.texts()).toContain("1,728.00");
});

test("requests a new range when the history period changes", async () => {
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    network: dataRoutes(),
  });
  await app.press("label:数据中心");
  await app.waitFor("贵州茅台");
  await app.press("label:历史区间");
  await app.press("近 90 日");
  await app.waitFor("label:历史区间");
  expect(app.texts()).toContain("近 90 日");
  expect(app.texts()).toContain("1,728.00");
});

test("renders the data center in a narrow window", async () => {
  const app = await open("./App.tsx", {
    width: 960,
    height: 720,
    network: dataRoutes(),
  });
  await app.press("label:打开导航");
  await app.press("label:数据中心");
  await app.waitFor("贵州茅台");
  expect(app.texts()).toContain("历史日线");
  expect(app.texts()).toContain("1,728.00");
});

test("shows the empty state when the history has no bars", async () => {
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    network: dataRoutes({
      [`GET ${API}/api/v1/stocks/600519/history?period=daily&days=30`]: {
        body: { ...history, data: [] },
      },
    }),
  });
  await app.press("label:数据中心");
  await app.waitFor("该股票暂无历史日线");
  expect(app.texts()).toContain("该股票暂无历史日线");
});

test("rejects an empty stock code before requesting data", async () => {
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    network: dataRoutes(),
  });
  await app.press("label:数据中心");
  await app.waitFor("贵州茅台");
  await app.clear("label:数据中心股票代码");
  await app.press("查询行情");
  await app.waitFor("请输入有效的股票代码（例如 600519、HK00700、AAPL）");
  expect(app.texts()).toContain("请输入有效的股票代码（例如 600519、HK00700、AAPL）");
});

// ---------------------------------------------------------------------------
// 提醒（alert-core）
// ---------------------------------------------------------------------------

const alertRule = {
  id: 7,
  name: "茅台跌破 1600",
  target_scope: "single_symbol",
  target: "600519",
  alert_type: "price_cross",
  parameters: { direction: "below", price: 1600 },
  severity: "warning",
  enabled: true,
  source: "api",
  cooldown_policy: null,
  notification_policy: null,
  last_triggered_at: null,
  cooldown_until: null,
  cooldown_active: false,
  created_at: "2026-12-28T15:00:00",
  updated_at: "2026-12-28T15:00:00",
};

function alertRoutes(overrides: Record<string, unknown> = {}) {
  return {
    [`GET ${API}/api/v1/alerts/rules?page_size=100`]: {
      body: { items: [alertRule], total: 1, page: 1, page_size: 100 },
    },
    [`GET ${API}/api/v1/alerts/triggers?page_size=50`]: {
      body: { items: [], total: 0, page: 1, page_size: 50 },
    },
    [`GET ${API}/api/v1/alerts/notifications?page_size=50`]: {
      body: { items: [], total: 0, page: 1, page_size: 50 },
    },
    ...overrides,
  };
}

test("lists alert rules with readable trigger condition", async () => {
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    network: alertRoutes(),
  });
  await app.press("label:提醒");
  await app.waitFor("茅台跌破 1600");
  const text = app.texts().join(" ");
  expect(text).toContain("价格穿越 · 600519 · 下穿 1,600.00");
  expect(text).toContain("共  1  条");
});

test("creates an alert rule from the dialog", async () => {
  let posted: Record<string, unknown> | null = null;
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    network: alertRoutes({
      [`POST ${API}/api/v1/alerts/rules`]: (request: { body: string }) => {
        posted = JSON.parse(request.body);
        return { status: 201, body: { ...alertRule, id: 8, name: "新建规则" } };
      },
    }),
  });
  await app.press("label:提醒");
  await app.waitFor("茅台跌破 1600");
  await app.press("新建提醒规则");
  await app.type("label:规则名称", "平安银行上穿 12");
  await app.type("label:提醒目标", "000001");
  await app.type("label:阈值", "12");
  await app.press("创建规则");
  await app.waitFor("提醒规则已创建");
  const body = posted as Record<string, unknown> | null;
  expect(body?.alert_type).toBe("price_cross");
  expect(body?.target).toBe("000001");
  expect(body?.target_scope).toBe("single_symbol");
});

test("shows the disabled-plugin state when alerts answer 503", async () => {
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    network: alertRoutes({
      [`GET ${API}/api/v1/alerts/rules?page_size=100`]: {
        status: 503,
        body: { error: "service_unavailable", message: "alert-core plugin is disabled" },
      },
    }),
  });
  await app.press("label:提醒");
  await app.waitFor("提醒中心不可用 · 暂不可用");
  expect(app.texts().join(" ")).toContain("该功能当前未启用，请联系管理员或检查系统配置后重试。");
});

test("toggles an alert rule enablement", async () => {
  let disabledHit = false;
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    network: alertRoutes({
      [`POST ${API}/api/v1/alerts/rules/7/disable`]: () => {
        disabledHit = true;
        return { body: { ...alertRule, enabled: false } };
      },
    }),
  });
  await app.press("label:提醒");
  await app.waitFor("茅台跌破 1600");
  await app.press("label:启用 茅台跌破 1600");
  await app.waitFor("规则已停用");
  expect(disabledHit).toBe(true);
});

// ---------------------------------------------------------------------------
// 决策信号
// ---------------------------------------------------------------------------

const decisionSignal = {
  id: 11,
  stock_code: "600519",
  stock_name: "贵州茅台",
  market: "cn",
  source_type: "analysis",
  source_agent: null,
  source_report_id: 3,
  trace_id: "trace-1",
  decision_profile: "balanced",
  market_phase: "intraday",
  trigger_source: "manual",
  action: "buy",
  action_label: "买入",
  confidence: 0.72,
  score: 86.5,
  horizon: "5d",
  entry_low: 1700,
  entry_high: 1720,
  stop_loss: 1650,
  target_price: 1850,
  invalidation: "跌破 1650 需要离场",
  watch_conditions: "放量站上 1780",
  reason: "趋势与量能同步改善",
  risk_summary: "追高风险",
  catalyst_summary: "业绩预增",
  evidence: null,
  data_quality_summary: null,
  plan_quality: "complete",
  status: "active",
  expires_at: null,
  created_at: "2026-12-28T14:30:00",
  updated_at: "2026-12-28T14:30:00",
  metadata: null,
};

const signalOutcome = {
  id: 5,
  signal_id: 11,
  horizon: "5d",
  engine_version: "v1",
  eval_status: "completed",
  outcome: "hit",
  direction_expected: "up",
  direction_correct: true,
  unable_reason: null,
  anchor_date: "2026-12-28",
  eval_window_days: 5,
  start_price: 1728,
  end_close: 1800,
  max_high: 1810,
  min_low: 1710,
  stock_return_pct: 4.17,
  action: "buy",
  market: "cn",
  market_phase: "intraday",
  source_type: "analysis",
  source_agent: null,
  plan_quality: "complete",
};

function signalRoutes(overrides: Record<string, unknown> = {}) {
  return {
    [`GET ${API}/api/v1/decision-signals?page=1&page_size=12`]: {
      body: { items: [decisionSignal], total: 1, page: 1, page_size: 12 },
    },
    [`GET ${API}/api/v1/decision-signals/outcomes/stats`]: {
      body: { total: 1, completed: 1, unable: 0, hit: 1, miss: 0, neutral: 0, hit_rate_pct: 100, avg_stock_return_pct: 4.17 },
    },
    [`GET ${API}/api/v1/decision-signals/outcomes?signal_id=11&page_size=50`]: {
      body: { items: [signalOutcome], total: 1, page: 1, page_size: 50 },
    },
    [`GET ${API}/api/v1/decision-signals/11/feedback`]: {
      body: { signal_id: 11, feedback_value: null, reason_code: null, note: null, source: null, created_at: null, updated_at: null },
    },
    ...overrides,
  };
}

test("lists decision signals with plan and outcome summary", async () => {
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    network: signalRoutes(),
  });
  await app.press("label:决策信号");
  await app.waitFor("贵州茅台");
  const text = app.texts().join(" ");
  expect(text).toContain("决策信号");
  expect(text).toContain("贵州茅台");
  expect(text).toContain("买入");
  expect(text).toContain("86.5");
  expect(text).toContain("100.00%");
  expect(text).toContain("共 1 条信号");
});

test("filters decision signals by stock code", async () => {
  const urls: string[] = [];
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    network: signalRoutes({
      [`GET ${API}/api/v1/decision-signals?stock_code=600519&page=1&page_size=12`]: (request: { url: string }) => {
        urls.push(request.url);
        return {
          body: { items: [decisionSignal], total: 1, page: 1, page_size: 12 },
        };
      },
    }),
  });
  await app.press("label:决策信号");
  await app.waitFor("贵州茅台");
  await app.type("label:按股票代码筛选", "600519");
  await app.press("label:应用筛选");
  await app.waitFor("已筛选");
  expect(urls.length).toBeGreaterThan(0);
});

test("shows the disabled-plugin state when decision signals answer 503", async () => {
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    network: signalRoutes({
      [`GET ${API}/api/v1/decision-signals?page=1&page_size=12`]: {
        status: 503,
        body: { error: "service_unavailable", message: "decision-signals-core plugin is disabled" },
      },
    }),
  });
  await app.press("label:决策信号");
  await app.waitFor("决策信号不可用 · 暂不可用");
});

test("opens signal detail with outcome and saves useful feedback", async () => {
  let feedbackBody: Record<string, unknown> | null = null;
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    network: signalRoutes({
      [`PUT ${API}/api/v1/decision-signals/11/feedback`]: (request: { body: string }) => {
        feedbackBody = JSON.parse(request.body);
        return {
          body: { signal_id: 11, feedback_value: "useful", reason_code: null, note: null, source: null, created_at: null, updated_at: null },
        };
      },
    }),
  });
  await app.press("label:决策信号");
  await app.waitFor("贵州茅台");
  await app.press("label:查看 600519 信号详情");
  await app.waitFor("后验结果");
  const text = app.texts().join(" ");
  expect(text).toContain("命中");
  expect(text).toContain("+4.17%");
  await app.press("label:反馈：有用");
  await app.waitFor("反馈已保存");
  const body = feedbackBody as Record<string, unknown> | null;
  expect(body?.feedback_value).toBe("useful");
});

test("marks a decision signal closed after confirmation", async () => {
  let patched: Record<string, unknown> | null = null;
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    network: signalRoutes({
      [`PATCH ${API}/api/v1/decision-signals/11/status`]: (request: { body: string }) => {
        patched = JSON.parse(request.body);
        return { body: { ...decisionSignal, status: "closed" } };
      },
    }),
  });
  await app.press("label:决策信号");
  await app.waitFor("贵州茅台");
  await app.press("label:查看 600519 信号详情");
  await app.waitFor("后验结果");
  await app.press("label:标记已结束");
  await app.waitFor("确认更新信号状态？");
  await app.press("label:确认标记状态");
  await app.waitFor("已标记已结束");
  const body = patched as Record<string, unknown> | null;
  expect(body?.status).toBe("closed");
});

// These exercise the real page and API client; only the HTTP boundary is stubbed.
const outcomeRunResult = {
  items: [signalOutcome], evaluated: 1, created: 1, updated: 0, skipped: 0, engine_version: "v1",
};
const reassessPreview = {
  preview: { action: "hold", score: 64, reason: "复用报告快照", horizon: "5d" },
  item: null, created: false, persist_status: null,
  warnings: [{ code: "snapshot_only", message: "报告快照警告" }], blocked_reason: null,
};

async function openSignalActions(
  overrides: Record<string, unknown> = {},
  dimensions = { width: 1440, height: 900 },
) {
  const app = await open("./App.tsx", {
    ...dimensions,
    storage: { [SERVER_BASE_KEY]: API },
    network: signalRoutes({
      [`GET ${API}/api/v1/decision-signals/11`]: { body: decisionSignal },
      ...overrides,
    }),
  });
  if (app.shows("label:打开导航")) await app.press("label:打开导航");
  await app.press("label:决策信号");
  await app.waitFor("贵州茅台");
  await app.press("label:查看 600519 信号详情");
  await app.waitFor("后验结果");
  await app.press("label:打开信号操作菜单");
  return app;
}

test("signal actions run outcomes only after confirmation and refresh detail outcomes and stats", async () => {
  const bodies: unknown[] = [];
  let outcomesGets = 0;
  let statsGets = 0;
  let detailGets = 0;
  const app = await openSignalActions({
    [`POST ${API}/api/v1/decision-signals/outcomes/run`]: (request: { body: string }) => {
      bodies.push(JSON.parse(request.body));
      return { body: outcomeRunResult, delay: 500 };
    },
    [`GET ${API}/api/v1/decision-signals/outcomes?signal_id=11&page_size=50`]: () => {
      outcomesGets++;
      return { body: { items: [{ ...signalOutcome, stock_return_pct: bodies.length ? 8.5 : 4.17 }], total: 1, page: 1, page_size: 50 } };
    },
    [`GET ${API}/api/v1/decision-signals/outcomes/stats`]: () => {
      statsGets++;
      return { body: { total: bodies.length ? 2 : 1 } };
    },
    [`GET ${API}/api/v1/decision-signals/11`]: () => {
      detailGets++;
      return { body: { ...decisionSignal, reason: bodies.length ? "已刷新信号依据" : decisionSignal.reason } };
    },
  });
  await app.press("label:运行后验评估");
  await app.waitFor("确认运行后验评估？");
  expect(bodies.length).toBe(0);
  await app.press("label:取消后验评估");
  expect(bodies.length).toBe(0);
  await app.press("label:打开信号操作菜单");
  await app.press("label:运行后验评估");
  const beforeOutcomes = outcomesGets;
  const beforeStats = statsGets;
  const beforeDetail = detailGets;
  await app.press("label:确认运行后验评估");
  await app.waitFor("后验评估完成");
  expect(bodies).toEqual([{ signal_id: 11 }]);
  await app.waitFor("+8.50%");
  await app.waitFor("已刷新信号依据");
  expect(outcomesGets).toBeGreaterThan(beforeOutcomes);
  expect(statsGets).toBeGreaterThan(beforeStats);
  expect(detailGets).toBeGreaterThan(beforeDetail);
  expect(app.texts().join(" ")).toContain("评估 1 · 新建 1 · 更新 0 · 跳过 0");
});

test("signal actions preview reassessment then explicitly persist the selected profile", async () => {
  const bodies: unknown[] = [];
  let listGets = 0;
  let outcomeGets = 0;
  let statsGets = 0;
  const app = await openSignalActions({
    [`POST ${API}/api/v1/decision-signals/reassess`]: (request: { body: string }) => {
      const body = JSON.parse(request.body);
      bodies.push(body);
      return { body: body.persist ? {
        ...reassessPreview, item: { ...decisionSignal, id: 12, decision_profile: "aggressive" },
        created: true, persist_status: "created",
      } : reassessPreview };
    },
    [`GET ${API}/api/v1/decision-signals?page=1&page_size=12`]: () => {
      listGets++;
      return { body: { items: [decisionSignal], total: 1, page: 1, page_size: 12 } };
    },
    [`GET ${API}/api/v1/decision-signals/12`]: { body: { ...decisionSignal, id: 12, decision_profile: "aggressive", reason: "持久化后的信号详情" } },
    [`GET ${API}/api/v1/decision-signals/outcomes?signal_id=12&page_size=50`]: () => {
      outcomeGets++;
      return { body: { items: [], total: 0, page: 1, page_size: 50 } };
    },
    [`GET ${API}/api/v1/decision-signals/12/feedback`]: { body: { signal_id: 12, feedback_value: null } },
    [`GET ${API}/api/v1/decision-signals/outcomes/stats`]: () => { statsGets++; return { body: { total: 1 } }; },
  });
  await app.press("label:重评估现有报告");
  await app.waitFor("label:预览重评估");
  expect(app.texts().join(" ")).toContain("基于已保存的现有报告");
  await app.press("label:重评估画像");
  await app.press("激进");
  await app.press("label:预览重评估");
  await app.waitFor("重评估预览");
  expect(bodies).toEqual([{ source_report_id: 3, decision_profile: "aggressive", persist: false }]);
  expect(app.texts().join(" ")).toContain("报告快照警告");
  await app.press("label:持久化重评估");
  await app.waitFor("确认持久化重评估？");
  await app.press("label:取消持久化重评估");
  expect(bodies.length).toBe(1);
  await app.press("label:持久化重评估");
  const beforeList = listGets;
  const beforeStats = statsGets;
  await app.press("label:确认持久化重评估");
  await app.waitFor("重评估已持久化");
  expect(bodies).toEqual([
    { source_report_id: 3, decision_profile: "aggressive", persist: false },
    { source_report_id: 3, decision_profile: "aggressive", persist: true },
  ]);
  await app.press("label:关闭重评估");
  await app.waitFor("持久化后的信号详情");
  expect(listGets).toBeGreaterThan(beforeList);
  expect(statsGets).toBeGreaterThan(beforeStats);
  expect(outcomeGets).toBeGreaterThan(0);
});

test("signal actions prevent duplicate outcome submits while busy", async () => {
  let calls = 0;
  const app = await openSignalActions({
    [`POST ${API}/api/v1/decision-signals/outcomes/run`]: () => {
      calls++;
      return { body: outcomeRunResult, delay: 1500 };
    },
  });
  await app.press("label:运行后验评估");
  await app.press("label:确认运行后验评估");
  await expect(app.press("label:确认运行后验评估")).rejects.toMatchObject({ code: "ERR_NSH_TEST_DISABLED" });
  await app.waitFor("后验评估完成");
  expect(calls).toBe(1);
});

test("signal actions hide reassessment without a source report", async () => {
  const app = await openSignalActions({
    [`GET ${API}/api/v1/decision-signals?page=1&page_size=12`]: {
      body: { items: [{ ...decisionSignal, source_report_id: null }], total: 1, page: 1, page_size: 12 },
    },
  });
  await app.waitFor("label:运行后验评估");
  expect(app.texts().join(" ").includes("重评估现有报告")).toBe(false);
  expect(app.requests().filter((r) => r.method === "POST").length).toBe(0);
});

for (const status of [400, 401, 409, 422, 503, 500]) {
  test(`signal actions outcome HTTP ${status} preserves server error and retries the same request`, async () => {
    const bodies: unknown[] = [];
    const app = await openSignalActions({
      [`POST ${API}/api/v1/decision-signals/outcomes/run`]: (request: { body: string }) => {
        bodies.push(JSON.parse(request.body));
        return bodies.length === 1
          ? { status, body: { error: `fixture_${status}`, message: `后验错误 ${status}` } }
          : { body: outcomeRunResult };
      },
    });
    await app.press("label:运行后验评估");
    await app.press("label:确认运行后验评估");
    await app.waitFor("label:重试后验评估");
    expect(app.texts().join(" ")).toContain(`后验错误 ${status}`);
    const guidance: Record<number, string> = { 400: "检查参数", 401: "重新登录", 409: "状态冲突", 422: "参数校验", 503: "服务暂不可用", 500: "手动重试" };
    expect(app.texts().join(" ")).toContain(guidance[status]);
    expect(bodies.length).toBe(1);
    await app.press("label:重试后验评估");
    await app.waitFor("后验评估完成");
    expect(bodies).toEqual([{ signal_id: 11 }, { signal_id: 11 }]);
  });
}

test("signal actions reassessment error retains preview and retries persistence, never previewing implicitly", async () => {
  const bodies: unknown[] = [];
  const app = await openSignalActions({
    [`POST ${API}/api/v1/decision-signals/reassess`]: (request: { body: string }) => {
      const body = JSON.parse(request.body);
      bodies.push(body);
      if (!body.persist) return { body: reassessPreview };
      if (bodies.length === 2) return { status: 400, body: { error: "guardrail_blocked", message: "风控阻止持久化" } };
      return { body: { ...reassessPreview, item: decisionSignal, persist_status: "existing" } };
    },
  });
  await app.press("label:重评估现有报告");
  await app.press("label:预览重评估");
  await app.waitFor("重评估预览");
  await app.press("label:持久化重评估");
  await app.press("label:确认持久化重评估");
  await app.waitFor("label:重试持久化重评估");
  expect(app.texts().join(" ")).toContain("风控阻止持久化");
  await app.press("label:重试持久化重评估");
  await app.waitFor("重评估已持久化");
  expect(bodies).toEqual([
    { source_report_id: 3, decision_profile: "balanced", persist: false },
    { source_report_id: 3, decision_profile: "balanced", persist: true },
    { source_report_id: 3, decision_profile: "balanced", persist: true },
  ]);
});

for (const status of [400, 401, 409, 422, 503, 500]) {
  test(`signal actions reassessment preview HTTP ${status} retries without persisting`, async () => {
    const bodies: unknown[] = [];
    const app = await openSignalActions({
      [`POST ${API}/api/v1/decision-signals/reassess`]: (request: { body: string }) => {
        bodies.push(JSON.parse(request.body));
        return bodies.length === 1
          ? { status, body: { error: `preview_${status}`, message: `预览错误 ${status}` } }
          : { body: reassessPreview };
      },
    });
    await app.press("label:重评估现有报告");
    await app.press("label:预览重评估");
    await app.waitFor("label:重试重评估预览");
    expect(app.texts().join(" ")).toContain(`预览错误 ${status}`);
    expect(bodies.length).toBe(1);
    await app.press("label:重试重评估预览");
    await app.waitFor("重评估预览");
    expect(bodies).toEqual([
      { source_report_id: 3, decision_profile: "balanced", persist: false },
      { source_report_id: 3, decision_profile: "balanced", persist: false },
    ]);
  });
}

test("signal actions close preview without a request and invalidate preview when profile changes", async () => {
  const bodies: unknown[] = [];
  const app = await openSignalActions({
    [`POST ${API}/api/v1/decision-signals/reassess`]: (request: { body: string }) => {
      bodies.push(JSON.parse(request.body));
      return { body: reassessPreview, delay: 1200 };
    },
  });
  await app.press("label:重评估现有报告");
  await app.press("label:关闭重评估");
  expect(bodies.length).toBe(0);
  await app.press("label:打开信号操作菜单");
  await app.press("label:重评估现有报告");
  await app.press("label:预览重评估");
  await expect(app.press("label:预览重评估")).rejects.toMatchObject({ code: "ERR_NSH_TEST_DISABLED" });
  await app.waitFor("重评估预览");
  expect(bodies.length).toBe(1);
  await app.press("label:重评估画像");
  await app.press("保守");
  expect(app.texts().join(" ").includes("持久化重评估")).toBe(false);
  await app.press("label:预览重评估");
  await app.waitFor("重评估预览");
  expect(bodies[1]).toEqual({ source_report_id: 3, decision_profile: "conservative", persist: false });
});

test("signal actions block persistence for a guardrail-blocked preview", async () => {
  const app = await openSignalActions({
    [`POST ${API}/api/v1/decision-signals/reassess`]: {
      body: { ...reassessPreview, blocked_reason: "fixture_guardrail_block" },
    },
  });
  await app.press("label:重评估现有报告");
  await app.press("label:预览重评估");
  await app.waitFor("重评估预览");
  expect(app.texts().join(" ")).toContain("fixture_guardrail_block");
  expect(app.texts().join(" ").includes("持久化重评估")).toBe(false);
  expect(app.requests().filter((r) => r.method === "POST").length).toBe(1);
});

test("signal actions retry failed detail refresh without repeating a successful mutation", async () => {
  let runs = 0;
  let details = 0;
  const app = await openSignalActions({
    [`POST ${API}/api/v1/decision-signals/outcomes/run`]: () => { runs++; return { body: outcomeRunResult }; },
    [`GET ${API}/api/v1/decision-signals/11`]: () => {
      details++;
      return details === 1 ? { status: 503, body: { message: "刷新详情失败" } }
        : { body: { ...decisionSignal, reason: "详情刷新重试成功" } };
    },
  });
  await app.press("label:运行后验评估");
  await app.press("label:确认运行后验评估");
  await app.waitFor("label:重试刷新信号详情");
  expect(runs).toBe(1);
  await app.press("label:重试刷新信号详情");
  await app.waitFor("详情刷新重试成功");
  expect(runs).toBe(1);
  expect(details).toBe(2);
});

test("signal actions recover from network errors with manual retry", async () => {
  let runs = 0;
  const app = await openSignalActions({
    [`POST ${API}/api/v1/decision-signals/outcomes/run`]: () => {
      runs++;
      return runs === 1 ? { error: "fixture connection reset" } : { body: outcomeRunResult };
    },
  });
  await app.press("label:运行后验评估");
  await app.press("label:确认运行后验评估");
  await app.waitFor("label:重试后验评估");
  expect(runs).toBe(1);
  await app.press("label:重试后验评估");
  await app.waitFor("后验评估完成");
  expect(runs).toBe(2);
});

test("signal actions review regression uses same-ID persisted item even if detail refresh fails", async () => {
  let detailGets = 0;
  const app = await openSignalActions({
    [`POST ${API}/api/v1/decision-signals/outcomes/run`]: { body: outcomeRunResult },
    [`GET ${API}/api/v1/decision-signals/11`]: () => {
      detailGets++;
      return detailGets === 1 ? { body: decisionSignal }
        : { status: 503, body: { message: "最新详情暂不可用" } };
    },
    [`POST ${API}/api/v1/decision-signals/reassess`]: (request: { body: string }) => ({
      body: JSON.parse(request.body).persist
        ? { ...reassessPreview, item: { ...decisionSignal, reason: "已保存的新信号依据" }, persist_status: "refreshed" }
        : reassessPreview,
    }),
  });
  await app.press("label:运行后验评估");
  await app.press("label:确认运行后验评估");
  await app.waitFor("后验评估完成");
  await app.waitUntil(() => detailGets === 1);
  await app.press("label:打开信号操作菜单");
  await app.press("label:重评估现有报告");
  await app.press("label:预览重评估");
  await app.waitFor("重评估预览");
  await app.press("label:持久化重评估");
  await app.press("label:确认持久化重评估");
  await app.waitFor("重评估已持久化");
  await app.press("label:关闭重评估");
  await app.waitFor("label:重试刷新信号详情");
  await app.waitFor("已保存的新信号依据");
});

test("signal actions review regression isolates feedback and outcome counts after changing signal identity", async () => {
  let feedbackGets = 0;
  const app = await openSignalActions({
    [`POST ${API}/api/v1/decision-signals/outcomes/run`]: { body: outcomeRunResult },
    [`GET ${API}/api/v1/decision-signals/11/feedback`]: { body: { signal_id: 11, feedback_value: "useful" } },
    [`POST ${API}/api/v1/decision-signals/reassess`]: (request: { body: string }) => ({
      body: JSON.parse(request.body).persist
        ? { ...reassessPreview, item: { ...decisionSignal, id: 12 }, persist_status: "created" }
        : reassessPreview,
    }),
    [`GET ${API}/api/v1/decision-signals/12`]: { body: { ...decisionSignal, id: 12 } },
    [`GET ${API}/api/v1/decision-signals/outcomes?signal_id=12&page_size=50`]: { body: { items: [], total: 0, page: 1, page_size: 50 } },
    [`GET ${API}/api/v1/decision-signals/12/feedback`]: () => {
      feedbackGets++;
      return feedbackGets === 1 ? { status: 503, body: { message: "新信号反馈暂不可用" } }
        : { body: { signal_id: 12, feedback_value: null } };
    },
  });
  await app.press("label:运行后验评估");
  await app.press("label:确认运行后验评估");
  await app.waitFor("后验评估完成");
  await app.press("label:打开信号操作菜单");
  await app.press("label:重评估现有报告");
  await app.press("label:预览重评估");
  await app.waitFor("重评估预览");
  await app.press("label:持久化重评估");
  await app.press("label:确认持久化重评估");
  await app.waitFor("重评估已持久化");
  await app.press("label:关闭重评估");
  expect(app.texts().join(" ").includes("你标记了：有用")).toBe(false);
  expect(app.shows("label:后验执行结果")).toBe(false);
  await app.press("label:重试信号反馈");
  await app.waitFor("尚未反馈");
  expect(feedbackGets).toBe(2);
});

test("signal actions review regression long preview scrolls without hiding confirmation controls", async () => {
  const app = await openSignalActions({
    [`POST ${API}/api/v1/decision-signals/reassess`]: { body: {
      ...reassessPreview,
      preview: { ...reassessPreview.preview, reason: "这是已保存报告中的长篇分析摘要。".repeat(160) },
      warnings: Array.from({ length: 15 }, (_, i) => ({ message: `风险警告 ${i + 1}：需要核对现有报告与当前市场的时效差异。` })),
    } },
  }, { width: 960, height: 640 });
  await app.press("label:重评估现有报告");
  await app.press("label:预览重评估");
  await app.waitFor("重评估预览");
  await app.scroll("label:重评估预览滚动区", 10000);
  const warning = app.layout("风险警告 15：需要核对现有报告与当前市场的时效差异。");
  expect(warning?.clipped).toBe(false);
  const persist = app.layout("label:持久化重评估");
  expect(persist?.clipped).toBe(false);
  expect((persist?.y ?? 999) + (persist?.height ?? 999) <= 640).toBe(true);
  await app.press("label:持久化重评估");
  await app.waitFor("确认持久化重评估？");
});

test("signal actions review regression serializes a pending status change against other operations", async () => {
  let patches = 0;
  const app = await openSignalActions({
    [`PATCH ${API}/api/v1/decision-signals/11/status`]: () => {
      patches++;
      return { body: { ...decisionSignal, status: "closed" }, delay: 2500 };
    },
  });
  await app.keyboard.press("escape");
  await app.press("label:标记已结束");
  await app.press("label:确认标记状态");
  await app.keyboard.press("escape");
  expect(app.shows("确认更新信号状态？")).toBe(true);
  await expect(app.press("label:取消状态更新")).rejects.toMatchObject({ code: "ERR_NSH_TEST_DISABLED" });
  await app.waitFor("已标记已结束");
  expect(patches).toBe(1);
  expect(app.requests().filter((r) => r.method === "POST").length).toBe(0);
});

test("deletes an alert rule after confirmation", async () => {
  let deleted = false;
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    network: alertRoutes({
      [`DELETE ${API}/api/v1/alerts/rules/7`]: () => {
        deleted = true;
        return { body: { deleted: 1 } };
      },
    }),
  });
  await app.press("label:提醒");
  await app.waitFor("茅台跌破 1600");
  await app.press("label:删除 茅台跌破 1600");
  await app.waitFor("删除这条提醒规则？");
  await app.press("label:确认删除规则");
  await app.waitFor("规则已删除");
  expect(deleted).toBe(true);
});

// ---------------------------------------------------------------------------
// 智能选股（screening-core）
// ---------------------------------------------------------------------------

const screeningStrategy = {
  name: "dual_low",
  display_name: "双低选股",
  description: "偏稳健的低估值筛选策略，叠加当日活跃度与形态确认。",
  version: "1.2",
  category: "value",
  tags: ["value", "defensive"],
  market_scope: ["cn"],
  analysis_skills: ["rsi_mean_reversion"],
  requires_daily_features: true,
  data_requirements: ["snapshot"],
  required_snapshot_fields: ["name", "amount", "price", "total_mv", "pe_ratio", "pb_ratio", "change_pct"],
  required_daily_fields: [],
  active_filters: ["exclude_st", "amount_min", "pe_ttm_min", "pb_max"],
  factor_weights: [
    ["value", 0.34],
    ["stability", 0.20],
    ["momentum", 0.10],
  ],
  profile_keys: {},
  style: {
    risk_profile: "defensive",
    holding_period: "watchlist",
    execution_style: "mean_reversion",
    market_regime: ["range_bound"],
    capital_profile: "medium_liquidity",
    ui_badge: "价值",
  },
};

const screeningCheck = {
  strategy: "dual_low",
  strategy_version: "1.2",
  market: "cn",
  provenance: "supplied_snapshot",
  passed: false,
  checks: [
    {
      filter: "pe_ttm_max",
      field: "pe_ttm",
      source_field: "pe_ratio",
      threshold: 15,
      current_value: 8,
      status: "pass",
      passed: true,
      missing_reason: null,
    },
    {
      filter: "pb_max",
      field: "pb",
      source_field: "pb_ratio",
      threshold: 2,
      current_value: 2.4,
      status: "fail",
      passed: false,
      missing_reason: null,
    },
  ],
};

const screeningPick = {
  rank: 1,
  code: "600001",
  name: "示例银行",
  final_score: 82.5,
  screen_score: 80.2,
  llm_score: null,
  ranking_reason: "估值与稳定性领先",
  risk_summary: "低估值修复",
  price: 10,
  change_pct: 1.5,
  amount: 500000000,
  total_mv: 60000000000,
  turnover_rate: 2.5,
  volume_ratio: 1.3,
  pe_ratio: 6,
  pb_ratio: 0.8,
  industry: "银行",
  concepts: "金融科技",
  risk_score: 20,
  risk_level: "low",
  risk_penalty: 0,
  risk_flags: [],
  excluded_by_risk: false,
  portfolio_penalty: 0,
  portfolio_flags: [],
  post_analysis_status: {},
  post_analysis_summaries: {},
  post_analysis_score_deltas: {},
  post_analysis_tags: [],
  factor_scores: { value: 88.1, stability: 74.2, momentum: 60.5 },
  industry_heat_score: 71,
  concept_heat_score: 40,
  board_heat_state: "",
  board_heat_summary: "银行:rank:3",
  macd_status: "",
  rsi_status: "",
  volume_ratio_20d: 1.1,
  daily_quality_score: 92,
  daily_quality_flags: "",
  daily_source: "",
  llm_confidence: null,
  llm_sector: "",
  llm_theme: "",
  llm_thesis: "",
  llm_risks: [],
  llm_catalysts: [],
};

const screeningResult = {
  strategy: "dual_low",
  market: "cn",
  strategy_version: "1.2",
  strategy_category: "value",
  analysis_skills: ["rsi_mean_reversion"],
  effective_factor_weights: [
    ["value", 0.34],
    ["stability", 0.20],
  ],
  snapshot_count: 3,
  after_filter_count: 2,
  picks: [screeningPick],
  run_id: "run-1",
  llm_ranked: false,
  ranking_mode: "rule",
  degradation: [],
  snapshot_source: "request",
  source_errors: [],
  post_analyzers: [],
  daily_enriched: false,
  daily_enrich_count: 0,
  risk_enabled: true,
  portfolio_diversity_enabled: true,
  portfolio_concentration_notes: [],
  result_variant_applied: false,
  result_variant_pool_size: 0,
  result_variant_rotated_slots: 0,
};

const screeningRun = {
  run_id: "run-1",
  strategy: "dual_low",
  market: "cn",
  snapshot_source: "request",
  snapshot_count: 3,
  after_filter_count: 2,
  candidate_count: 1,
  llm_ranked: false,
  daily_enriched: false,
  created_at: "2026-12-28T15:00:00",
  result: screeningResult,
};

function screeningRoutes(overrides: Record<string, unknown> = {}) {
  return {
    [`GET ${API}/api/v1/screening/strategies`]: {
      body: { strategies: [screeningStrategy] },
    },
    [`GET ${API}/api/v1/screening/views`]: { body: { views: [] } },
    [`GET ${API}/api/v1/screening/history?limit=20`]: {
      body: {
        runs: [
          {
            run_id: "run-1",
            strategy: "dual_low",
            market: "cn",
            snapshot_count: 3,
            after_filter_count: 2,
            candidate_count: 1,
            created_at: "2026-12-28T15:00:00",
          },
        ],
      },
    },
    ...overrides,
  };
}

test("lists screening strategies with metadata and switches tabs", async () => {
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    network: screeningRoutes(),
  });
  await app.press("label:智能选股");
  await app.waitFor("双低选股");
  const text = app.texts().join(" ").replace(/\s+/g, " ");
  expect(text).toContain("双低选股");
  expect(text).toContain("dual_low");
  expect(text).toContain("价值");
  expect(text).toContain("4 项硬过滤");
  expect(text).toContain("1 / 1 个策略");
  await app.press("role:tab[硬过滤检查]");
  await app.waitFor("尚未执行硬过滤检查");
  await app.press("role:tab[运行选股]");
  await app.waitFor("尚未运行选股");
});

test("checks hard filters and shows per-condition result", async () => {
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    network: screeningRoutes({
      [`POST ${API}/api/v1/screening/screen/check`]: { body: screeningCheck },
    }),
  });
  await app.press("label:智能选股");
  await app.waitFor("双低选股");
  await app.press("role:tab[硬过滤检查]");
  await app.waitFor("尚未执行硬过滤检查");
  await app.press("label:检查硬过滤条件");
  await app.waitFor("存在未通过条件");
  const text = app.texts().join(" ");
  expect(text).toContain("市盈率上限");
  expect(text).toContain("市净率上限");
  expect(text).toContain("未通过");
});

test("runs screening and shows ranked picks with factors", async () => {
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    network: screeningRoutes({
      [`POST ${API}/api/v1/screening/screen`]: { body: screeningResult },
    }),
  });
  await app.press("label:智能选股");
  await app.waitFor("双低选股");
  await app.press("role:tab[运行选股]");
  await app.waitFor("尚未运行选股");
  await app.press("label:运行选股");
  await app.waitFor("示例银行");
  const text = app.texts().join(" ");
  expect(text).toContain("示例银行");
  expect(text).toContain("82.50");
  expect(text).toContain("低风险");
  await app.press("label:展开 600001 选股依据");
  await app.waitFor("估值与稳定性领先");
  expect(app.texts().join(" ").replace(/\s+/g, " ")).toContain("估值 88.10");
});

test("shows the disabled-plugin state when screening answers 503", async () => {
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    network: screeningRoutes({
      [`GET ${API}/api/v1/screening/strategies`]: {
        status: 503,
        body: { error: "service_unavailable", message: "screening-core plugin is disabled" },
      },
    }),
  });
  await app.press("label:智能选股");
  await app.waitFor("智能选股不可用 · 暂不可用");
});

test("opens a persisted screening run from history", async () => {
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    network: screeningRoutes({
      [`GET ${API}/api/v1/screening/history/run-1`]: { body: screeningRun },
    }),
  });
  await app.press("label:智能选股");
  await app.waitFor("双低选股");
  await app.press("text:历史记录");
  await app.waitFor(fmtDateTime("2026-12-28T15:00:00"));
  await app.waitFor("run-1");
  await app.press("label:查看选股运行 run-1");
  await app.waitFor("示例银行");
  const text = app.texts().join(" ").replace(/\s+/g, " ");
  expect(text).toContain("82.50");
  expect(text).toContain("运行 run-1");
});


test("loads and deletes a saved screening view", async () => {
  let deletedId = "";
  const savedView = {
    id: "view-1",
    name: "A 股双低稳健",
    strategy: "dual_low",
    market: "cn",
    params: { max_results: 5, risk_enabled: false, portfolio_diversity_enabled: true },
    created_at: "2026-12-28T15:00:00",
    updated_at: "2026-12-28T15:00:00",
  };
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    network: screeningRoutes({
      [`GET ${API}/api/v1/screening/views`]: { body: { views: [savedView] } },
      [`DELETE ${API}/api/v1/screening/views/view-1`]: () => {
        deletedId = "view-1";
        return { body: { deleted: 1 } };
      },
    }),
  });
  await app.press("label:智能选股");
  await app.press("label:展开保存的视图");
  await app.waitFor("A 股双低稳健");
  expect(app.texts().join(" ")).toContain("双低选股");
  await app.press("label:载入视图 A 股双低稳健");
  await app.waitFor("已载入视图：A 股双低稳健");
  await app.press("label:删除视图 A 股双低稳健");
  await app.waitFor("删除这个保存视图？");
  await app.press("label:确认删除视图");
  await app.waitFor("视图已删除");
  expect(deletedId).toBe("view-1");
});

test("saves current screening settings as a view", async () => {
  let posted: Record<string, unknown> | null = null;
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    network: screeningRoutes({
      [`POST ${API}/api/v1/screening/views`]: (request: { body: string }) => {
        posted = JSON.parse(request.body);
        return {
          status: 201,
          body: {
            id: "view-2",
            name: "我的选股视图",
            strategy: "dual_low",
            market: "cn",
            params: { max_results: null, risk_enabled: true, portfolio_diversity_enabled: true },
            created_at: null,
            updated_at: null,
          },
        };
      },
    }),
  });
  await app.press("label:智能选股");
  await app.waitFor("保存的视图");
  await app.press("label:展开保存的视图");
  await app.type("label:视图名称", "我的选股视图");
  await app.press("label:保存当前视图");
  await app.waitFor("视图已保存");
  const body = posted as Record<string, unknown> | null;
  expect(body?.name).toBe("我的选股视图");
  expect(body?.strategy).toBe("dual_low");
  expect(body?.market).toBe("cn");
  expect((body?.params as Record<string, unknown> | undefined)?.risk_enabled).toBe(true);
});

// ---------------------------------------------------------------------------
// 真实持仓（portfolio-core）
// ---------------------------------------------------------------------------

const portfolioPosition = {
  symbol: "600519",
  market: "cn",
  currency: "CNY",
  quantity: 100,
  avg_cost: 1600,
  total_cost: 160000,
  last_price: 1728,
  market_value_base: 172800,
  unrealized_pnl_base: 12800,
  unrealized_pnl_pct: 8,
  valuation_currency: "CNY",
  price_source: "tencent",
  price_date: "2026-12-28",
  price_stale: false,
  price_available: true,
};

const portfolioAccount = {
  id: 1,
  owner_id: null,
  name: "华泰主账户",
  broker: "huatai",
  market: "cn",
  base_currency: "CNY",
  is_active: true,
  created_at: "2026-12-28T09:00:00",
  updated_at: "2026-12-28T09:00:00",
};

const portfolioSnapshot = {
  as_of: "2026-12-28",
  cost_method: "fifo",
  currency: "CNY",
  account_count: 1,
  total_cash: 20000,
  total_market_value: 172800,
  total_equity: 192800,
  realized_pnl: 0,
  unrealized_pnl: 12800,
  fee_total: 5,
  tax_total: 0,
  fx_stale: false,
  data_quality: "ok",
  limitations: [],
  accounts: [
    {
      account_id: 1,
      account_name: "华泰主账户",
      owner_id: null,
      broker: "huatai",
      market: "cn",
      base_currency: "CNY",
      as_of: "2026-12-28",
      cost_method: "fifo",
      total_cash: 20000,
      total_market_value: 172800,
      total_equity: 192800,
      realized_pnl: 0,
      unrealized_pnl: 12800,
      fee_total: 5,
      tax_total: 0,
      fx_stale: false,
      positions: [portfolioPosition],
    },
  ],
};

const portfolioRisk = {
  as_of: "2026-12-28",
  account_id: null,
  cost_method: "fifo",
  currency: "CNY",
  thresholds: { concentration_alert_pct: 50, drawdown_alert_pct: 10, stop_loss_alert_pct: 8 },
  concentration: { triggered: true, alert_pct: 50, items: [{ symbol: "600519", pct: 89.63 }] },
  drawdown: { triggered: false, alert_pct: 10, max_drawdown_pct: 4.2 },
  stop_loss: { triggered: false, alert_pct: 8, items: [{ symbol: "600519", status: "near", drawdown_pct: 3.1 }] },
};

const portfolioTrade = {
  id: 42,
  account_id: 1,
  trade_uid: null,
  symbol: "600519",
  market: "cn",
  currency: "CNY",
  trade_date: "2026-12-01",
  side: "buy",
  quantity: 100,
  price: 1600,
  fee: 5,
  tax: 0,
  note: null,
  created_at: "2026-12-01T10:00:00",
};

function portfolioRoutes(overrides: Record<string, unknown> = {}) {
  return {
    [`GET ${API}/api/v1/portfolio/accounts`]: { body: { accounts: [portfolioAccount] } },
    [`GET ${API}/api/v1/portfolio/snapshot?cost_method=fifo`]: { body: portfolioSnapshot },
    [`GET ${API}/api/v1/portfolio/risk?cost_method=fifo`]: { body: portfolioRisk },
    [`GET ${API}/api/v1/portfolio/trades?page=1&page_size=20`]: {
      body: { items: [portfolioTrade], total: 1, page: 1, page_size: 20 },
    },
    [`GET ${API}/api/v1/portfolio/imports/csv/brokers`]: {
      body: { brokers: [{ broker: "huatai", aliases: ["ht"], display_name: "华泰证券" }] },
    },
    [`GET ${API}/api/v1/portfolio/imports/formats`]: {
      body: {
        formats: [
          { format: "flex", brokers: ["ibkr"], description: "Interactive Brokers Flex 报表" },
          { format: "xlsx", brokers: [], description: "Excel 交易流水" },
          { format: "text", brokers: [], description: "纯文本交易记录" },
        ],
      },
    },
    ...overrides,
  };
}

test("renders holdings, risk report and account summary", async () => {
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    network: portfolioRoutes(),
  });
  await app.press("label:真实持仓");
  await app.waitFor("华泰主账户");
  const text = app.texts().join(" ").replace(/\s+/g, " ");
  expect(text).toContain("总权益");
  expect(text).toContain("192,800.00");
  expect(text).toContain("+12,800.00");
  expect(text).toContain("FIFO 先进先出");
  expect(text).toContain("账户快照 · 截至 2026-12-28");
  expect(text).toContain("600519");
  expect(text).toContain("风险报告");
  expect(text).toContain("集中度高：600519");
  expect(text).toContain("89.63%");
  expect(text).toContain("止损接近：600519");
});

test("creates a trade from the trade dialog", async () => {
  let posted: Record<string, unknown> | null = null;
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    network: portfolioRoutes({
      [`POST ${API}/api/v1/portfolio/trades`]: (request: { body: string }) => {
        posted = JSON.parse(request.body);
        return { status: 201, body: { id: 43 } };
      },
    }),
  });
  await app.press("label:真实持仓");
  await app.waitFor("华泰主账户");
  await app.press("label:快捷录入交易");
  await app.waitFor("买入/卖出会进入 FIFO 或加权平均成本重放。");
  await app.press("label:交易账户");
  await app.press("华泰主账户");
  await app.type("label:交易股票代码", "000001");
  await app.type("label:交易数量", "200");
  await app.type("label:成交价格", "12.5");
  await app.press("label:提交交易");
  await app.waitFor("交易已录入");
  const body = posted as Record<string, unknown> | null;
  expect(body?.symbol).toBe("000001");
  expect(body?.side).toBe("buy");
  expect(body?.quantity).toBe(200);
  expect(body?.price).toBe(12.5);
});

test("deletes a trade after confirmation", async () => {
  let deleted = false;
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    network: portfolioRoutes({
      [`DELETE ${API}/api/v1/portfolio/trades/42`]: () => {
        deleted = true;
        return { body: { deleted: 1 } };
      },
    }),
  });
  await app.press("label:真实持仓");
  await app.waitFor("华泰主账户");
  await app.press("role:tab[交易流水]");
  await app.waitFor("共 1 条交易");
  await app.press("label:删除交易 42");
  await app.waitFor("删除这笔交易？");
  await app.press("label:确认删除交易");
  await app.waitFor("交易已删除");
  expect(deleted).toBe(true);
});

test("parses and commits a CSV import", async () => {
  let parsedBody: Record<string, unknown> | null = null;
  let committedBody: Record<string, unknown> | null = null;
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    network: portfolioRoutes({
      [`POST ${API}/api/v1/portfolio/imports/csv/parse-json`]: (request: { body: string }) => {
        parsedBody = JSON.parse(request.body);
        return {
          body: {
            broker: "huatai",
            record_count: 1,
            skipped_count: 0,
            error_count: 0,
            records: [
              {
                trade_date: "2026-12-01",
                symbol: "600519",
                side: "buy",
                quantity: 100,
                price: 1600,
                fee: 5,
                tax: 0,
                trade_uid: null,
                dedup_hash: "hash-1",
                currency: "CNY",
              },
            ],
            errors: [],
          },
        };
      },
      [`POST ${API}/api/v1/portfolio/imports/csv/commit-json`]: (request: { body: string }) => {
        committedBody = JSON.parse(request.body);
        return {
          body: {
            account_id: 1,
            record_count: 1,
            inserted_count: 1,
            duplicate_count: 0,
            failed_count: 0,
            dry_run: false,
            errors: [],
          },
        };
      },
    }),
  });
  await app.press("label:真实持仓");
  await app.waitFor("华泰主账户");
  await app.press("role:tab[CSV 导入]");
  await app.waitFor("尚未解析 CSV");
  await app.press("label:CSV 券商");
  await app.press("华泰证券");
  await app.press("label:CSV 导入账户");
  await app.press("华泰主账户");
  await app.type("label:CSV 内容", "date,symbol,side,quantity,price\n2026-12-01,600519,buy,100,1600");
  await app.press("label:解析 CSV");
  await app.waitFor("解析完成：1 条记录");
  expect(app.texts()).toContain("600519");
  await app.press("label:导入 CSV 到账户");
  await app.press("label:确认导入交易");
  await app.waitFor("导入完成");
  const parse = parsedBody as Record<string, unknown> | null;
  expect(typeof parse?.content_base64).toBe("string");
  expect((parse?.content_base64 as string).length).toBeGreaterThan(10);
  expect((committedBody as Record<string, unknown> | null)?.account_id).toBe(1);
});


test("parses and commits a Flex portfolio import", async () => {
  let parsedBody: Record<string, unknown> | null = null;
  let committedBody: Record<string, unknown> | null = null;
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    network: portfolioRoutes({
      [`POST ${API}/api/v1/portfolio/imports/flex/parse-json`]: (request: { body: string }) => {
        parsedBody = JSON.parse(request.body);
        return {
          body: {
            broker: "flex",
            record_count: 1,
            skipped_count: 0,
            error_count: 0,
            records: [
              {
                trade_date: "2026-12-02",
                symbol: "AAPL",
                side: "buy",
                quantity: 10,
                price: 210.5,
                fee: 1,
                tax: 0,
                trade_uid: null,
                dedup_hash: "flex-hash-1",
                currency: "USD",
              },
            ],
            errors: [],
          },
        };
      },
      [`POST ${API}/api/v1/portfolio/imports/flex/commit-json`]: (request: { body: string }) => {
        committedBody = JSON.parse(request.body);
        return {
          body: {
            account_id: 1,
            record_count: 1,
            inserted_count: 1,
            duplicate_count: 0,
            failed_count: 0,
            dry_run: false,
            errors: [],
          },
        };
      },
    }),
  });
  await app.press("label:真实持仓");
  await app.waitFor("华泰主账户");
  await app.press("role:tab[CSV 导入]");
  await app.waitFor("尚未解析 CSV");
  await app.press("label:导入格式");
  await app.press("Flex");
  await app.waitFor("Flex 内容");
  await app.press("label:Flex 导入账户");
  await app.press("华泰主账户");
  await app.type("label:Flex 内容", "<FlexQueryResponse></FlexQueryResponse>");
  await app.press("label:解析 Flex");
  await app.waitFor("解析完成：1 条记录");
  expect(app.texts()).toContain("AAPL");
  await app.press("label:导入 Flex 到账户");
  await app.press("label:确认导入交易");
  await app.waitFor("导入完成");
  const parse = parsedBody as Record<string, unknown> | null;
  expect(typeof parse?.content_base64).toBe("string");
  expect((parse?.content_base64 as string).length).toBeGreaterThan(10);
  const commit = committedBody as Record<string, unknown> | null;
  expect(commit?.account_id).toBe(1);
  expect(commit?.dry_run).toBe(false);
});

test("shows the disabled-plugin state when portfolio answers 503", async () => {
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    network: portfolioRoutes({
      [`GET ${API}/api/v1/portfolio/snapshot?cost_method=fifo`]: {
        status: 503,
        body: { error: "service_unavailable", message: "portfolio-core plugin is disabled" },
      },
    }),
  });
  await app.press("label:真实持仓");
  await app.waitFor("组合不可用 · 暂不可用");
});

// ---------------------------------------------------------------------------
// 历史回测（backtest-core）
// ---------------------------------------------------------------------------

const backtestStrategies = [
  { id: "ma_cross", label: "均线交叉", description: "快速均线上穿慢速均线买入，下穿卖出" },
  { id: "buy_and_hold", label: "买入持有", description: "首个交易日开盘买入并持有至窗口结束" },
  { id: "rsi_reversion", label: "RSI 均值回归", description: "Wilder RSI 低位买入、高位卖出" },
];

const backtestHistory = {
  stock_code: "600519",
  stock_name: "贵州茅台",
  period: "daily",
  price_adjustment: "qfq",
  ohlc_synthesized: false,
  data: [
    { date: "2026-12-21", open: 1700, high: 1710, low: 1690, close: 1705, volume: 100000, amount: 170000000, change_percent: 0.4 },
    { date: "2026-12-22", open: 1705, high: 1720, low: 1700, close: 1712, volume: 110000, amount: 188000000, change_percent: 0.41 },
    { date: "2026-12-23", open: 1712, high: 1735, low: 1708, close: 1728, volume: 120000, amount: 207000000, change_percent: 0.93 },
  ],
};

const parameterizedResult = {
  symbol: "600519",
  strategy: "ma_cross",
  start_date: "2026-12-21",
  end_date: "2026-12-23",
  params: {
    strategy: "ma_cross",
    fast_period: 5,
    slow_period: 20,
    rsi_period: 14,
    rsi_buy_below: 30,
    rsi_sell_above: 70,
    initial_cash: 100000,
    commission_bps: 3,
    slippage_bps: 2,
    position_pct: 1,
    risk_free_rate_pct: 2,
    symbol: "600519",
  },
  initial_cash: 100000,
  final_equity: 112500,
  total_return_pct: 12.5,
  annualized_return_pct: 18.25,
  benchmark_return_pct: 8.1,
  excess_return_pct: 4.4,
  max_drawdown_pct: 6.2,
  sharpe_ratio: 1.42,
  sortino_ratio: 1.88,
  calmar_ratio: 2.1,
  volatility_pct: 15.4,
  win_rate_pct: 100,
  profit_factor: 2.35,
  trade_count: 1,
  trades: [
    {
      entry_date: "2026-12-21",
      exit_date: "2026-12-23",
      entry_price: 1700,
      exit_price: 1728,
      quantity: 62.3,
      pnl: 12500,
      return_pct: 12.5,
      holding_days: 2,
      exit_reason: "window_end",
    },
  ],
  equity_curve: [
    { date: "2026-12-21", equity: 100000, benchmark: 100000, drawdown_pct: 0 },
    { date: "2026-12-22", equity: 105200, benchmark: 102400, drawdown_pct: 0 },
    { date: "2026-12-23", equity: 112500, benchmark: 108100, drawdown_pct: 2.1 },
  ],
  monthly_returns: { "2026-11": 3.2, "2026-12": 9.1 },
  assumptions: [
    { key: "execution_price", value: "next_open" },
    { key: "corporate_actions", value: "adjusted_or_unadjusted_eod_as_supplied" },
    { key: "future_enum", value: "some_new_enum_value" },
  ],
  warnings: [],
};

const backtestSummary = {
  scope: "overall",
  code: null,
  eval_window_days: 10,
  engine_version: "v1",
  total_evaluations: 12,
  completed_count: 10,
  insufficient_count: 2,
  long_count: 8,
  cash_count: 4,
  win_count: 6,
  loss_count: 3,
  neutral_count: 1,
  direction_accuracy_pct: 66.7,
  win_rate_pct: 60,
  neutral_rate_pct: 10,
  avg_stock_return_pct: 2.45,
  avg_simulated_return_pct: 1.8,
  stop_loss_trigger_rate: 20,
  take_profit_trigger_rate: 30,
};

const backtestResultItem = {
  analysis_history_id: 101,
  analysis_query_id: "q-101",
  analysis_created_at: "2026-12-01T09:30:00",
  code: "600519",
  stock_name: "贵州茅台",
  analysis_date: "2026-12-01",
  eval_window_days: 10,
  engine_version: "v1",
  eval_status: "completed",
  evaluated_at: "2026-12-15T15:00:00",
  operation_advice: "buy",
  position_recommendation: "long",
  start_price: 1600,
  end_close: 1728,
  max_high: 1740,
  min_low: 1580,
  stock_return_pct: 8,
  actual_return_pct: 8,
  actual_movement: "up",
  direction_expected: "up",
  direction_correct: true,
  outcome: "win",
  stop_loss: 1520,
  take_profit: 1760,
  hit_stop_loss: false,
  hit_take_profit: false,
  first_hit: "take_profit",
  first_hit_date: "2026-12-12",
  first_hit_trading_days: 9,
  simulated_entry_price: 1605,
  simulated_exit_price: 1720,
  simulated_exit_reason: "window_end",
  simulated_return_pct: 7.16,
};

function backtestRoutes(overrides: Record<string, unknown> = {}) {
  return {
    [`GET ${API}/api/v1/backtest/strategies`]: { body: { strategies: backtestStrategies } },
    [`GET ${API}/api/v1/stocks/600519/history?period=daily&days=250`]: { body: backtestHistory },
    [`GET ${API}/api/v1/backtest/performance`]: { body: backtestSummary },
    [`GET ${API}/api/v1/backtest/results?page=1&limit=20`]: {
      body: { total: 1, page: 1, limit: 20, items: [backtestResultItem] },
    },
    ...overrides,
  };
}

test("loads bars and runs a parameterized backtest", async () => {
  let posted: Record<string, unknown> | null = null;
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    network: backtestRoutes({
      [`POST ${API}/api/v1/backtest/parameterized`]: (request: { body: string }) => {
        posted = JSON.parse(request.body);
        return { body: parameterizedResult };
      },
    }),
  });
  await app.press("label:历史回测");
  await app.waitFor("尚未运行参数回测");
  await app.press("label:获取行情");
  await app.waitFor("行情已就绪");
  await app.press("label:运行参数回测");
  await app.waitFor("回测结果");
  const text = app.texts().join(" ").replace(/\s+/g, " ");
  expect(text).toContain("最大回撤");
  expect(text).toContain("月度表现");
  expect(text).toContain("交易明细");
  expect(text).toContain("2026-12-21");
  expect(text).toContain("窗口结束");
  expect(text).toContain("62.30");
  expect(text).toContain("基准：买入持有");
  expect(text).toContain("公司行为");
  expect(text).toContain("按所提供复权/未复权日线");
  expect(text).not.toContain("corporate_actions");
  expect(text).not.toContain("adjusted_or_unadjusted");
  expect(text).not.toContain("future_enum");
  expect(text).toContain("其他参数");
  expect(text).toContain("其他");
  const body = posted as Record<string, unknown> | null;
  expect((body?.bars as unknown[]).length).toBe(3);
  expect((body?.params as Record<string, unknown>)?.strategy).toBe("ma_cross");
  expect((body?.params as Record<string, unknown>)?.position_pct).toBe(1);
});

test("validates the stock code before running a backtest", async () => {
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    network: backtestRoutes(),
  });
  await app.press("label:历史回测");
  await app.waitFor("尚未运行参数回测");
  await app.clear("label:回测股票代码");
  await app.press("label:运行参数回测");
  await app.waitFor("请输入股票代码");
});

test("shows the disabled-plugin state when backtest answers 503", async () => {
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    network: backtestRoutes({
      [`GET ${API}/api/v1/backtest/strategies`]: {
        status: 503,
        body: { error: "service_unavailable", message: "backtest-core plugin is disabled" },
      },
    }),
  });
  await app.press("label:历史回测");
  await app.waitFor("回测不可用 · 暂不可用");
});

test("shows archived evaluation performance and expands a result", async () => {
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    network: backtestRoutes(),
  });
  await app.press("label:历史回测");
  await app.waitFor("参数回测");
  await app.press("role:tab[建议后验]");
  await app.waitFor("绩效汇总");
  await app.waitFor("贵州茅台");
  const text = app.texts().join(" ").replace(/\s+/g, " ");
  expect(text).toContain("66.70%");
  expect(text).toContain("共 1 条后验记录");
  await app.press("label:展开后验明细 101");
  await app.waitFor("方向判断");
  const detail = app.texts().join(" ").replace(/\s+/g, " ");
  expect(detail).toContain("窗口结束");
  expect(detail).toContain("方向正确");
  expect(detail).toContain("1,605.00");
});

test("runs archived evaluation and reports processed counts", async () => {
  let posted: Record<string, unknown> | null = null;
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    network: backtestRoutes({
      [`POST ${API}/api/v1/backtest/run`]: (request: { body: string }) => {
        posted = JSON.parse(request.body);
        return {
          body: {
            processed: 4,
            saved: 3,
            completed: 3,
            insufficient: 1,
            errors: 0,
            applied_eval_window_days: 10,
            message: null,
            diagnostics: {},
          },
        };
      },
    }),
  });
  await app.press("label:历史回测");
  await app.waitFor("参数回测");
  await app.press("role:tab[建议后验]");
  await app.waitFor("绩效汇总");
  await app.press("label:运行后验评估");
  await app.waitFor("后验评估完成：处理 4 条，保存 3 条");
  const body = posted as Record<string, unknown> | null;
  expect(body?.eval_window_days).toBe(10);
  expect(body?.limit).toBe(200);
  expect(body?.force).toBe(false);
});

// ---------------------------------------------------------------------------
// 策略问股（agent-core）
// ---------------------------------------------------------------------------

const agentStrategies = [
  { id: "bull_trend", name: "趋势多头", description: "识别均线多头排列与回踩买点", category: "技术面" },
  { id: "chan_theory", name: "缠论结构", description: "基于缠论识别中枢与买卖点", category: "技术面" },
];

const agentStatus = {
  backend: "rig",
  available: true,
  experimental: false,
  version: "0.1.0",
  error_code: null,
  message: null,
};

const agentSessions = [
  { session_id: "sess-1", title: "茅台趋势分析", message_count: 2, created_at: "2026-12-28T09:30:00", last_active: "2026-12-28T09:35:00" },
  { session_id: "sess-2", title: "宁德时代风险", message_count: 1, created_at: "2026-12-27T14:00:00", last_active: "2026-12-27T14:02:00" },
];

function agentRoutes(overrides: Record<string, unknown> = {}) {
  return {
    [`GET ${API}/api/v1/agent/strategies`]: {
      body: { strategies: agentStrategies, default_strategy_id: "bull_trend" },
    },
    [`GET ${API}/api/v1/agent/status`]: { body: agentStatus },
    [`GET ${API}/api/v1/agent/chat/sessions?limit=50`]: { body: { sessions: agentSessions } },
    ...overrides,
  };
}

function sseBody(events: unknown[]): string {
  return events.map((event) => `data: ${JSON.stringify(event)}\n\n`).join("");
}

const SSE_HEADERS = { "content-type": "text/event-stream; charset=utf-8" };

test("lists agent strategies and sends a chat message", async () => {
  let posted: Record<string, unknown> | null = null;
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    network: agentRoutes({
      [`POST ${API}/api/v1/agent/chat/stream`]: (request: { body: string }) => {
        posted = JSON.parse(request.body);
        return {
          headers: SSE_HEADERS,
          body: sseBody([
            { type: "RUN_STARTED", threadId: "sess-new", runId: "r-1" },
            { type: "TEXT_MESSAGE_START", messageId: "m-1", role: "assistant" },
            { type: "TEXT_MESSAGE_CONTENT", messageId: "m-1", delta: "均线呈多头排列，建议关注回踩机会。" },
            { type: "TEXT_MESSAGE_END", messageId: "m-1" },
            { type: "RUN_FINISHED", threadId: "sess-new", runId: "r-1" },
          ]),
        };
      },
    }),
  });
  await app.press("label:策略问股");
  await app.waitFor("分析策略");
  await app.waitFor("趋势多头");
  await app.waitFor("缠论结构");
  expect(app.texts()).toContain("茅台趋势分析");
  await app.press("label:选择策略 缠论结构");
  await app.type("label:策略问股输入", "分析 600519 的趋势");
  await app.press("label:发送问题");
  await app.waitFor("均线呈多头排列，建议关注回踩机会。");
  const text = app.texts().join(" ").replace(/\s+/g, " ");
  expect(text).toContain("分析 600519 的趋势");
  expect(text).toContain("会话 sess-new");
  const body = posted as Record<string, unknown> | null;
  expect(body?.message).toBe("分析 600519 的趋势");
  expect((body?.skills as string[])?.[0]).toBe("chan_theory");
  expect(body?.session_id).toBe(undefined);
});

test("streams agent text deltas and a tool trace across split SSE chunks", async () => {
  const full = [
    ": keep-alive comment\n\n",
    sseBody([
      { type: "RUN_STARTED", threadId: "sess-stream", runId: "r-2" },
      { type: "TOOL_CALL_START", toolCallId: "tc-1", toolCallName: "get_realtime_quote", parentMessageId: "m-2" },
      { type: "TOOL_CALL_ARGS", toolCallId: "tc-1", delta: '{"code":"600519"}' },
      { type: "TOOL_CALL_END", toolCallId: "tc-1" },
    ]),
    // Multi-line `data:` frame (JSON whitespace may span lines).
    'data: {"type":"TOOL_CALL_RESULT","messageId":"m-3",\ndata: "toolCallId":"tc-1","role":"tool","content":"贵州茅台 最新价 1728.00"}\n\n',
    sseBody([
      { type: "TEXT_MESSAGE_START", messageId: "m-2", role: "assistant" },
      { type: "TEXT_MESSAGE_CONTENT", messageId: "m-2", delta: "均线" },
      { type: "TEXT_MESSAGE_CONTENT", messageId: "m-2", delta: "多头排列。" },
      { type: "TEXT_MESSAGE_END", messageId: "m-2" },
      { type: "RUN_FINISHED", threadId: "sess-stream", runId: "r-2" },
    ]),
  ].join("");
  const cut1 = 43;
  const cut2 = Math.floor(full.length / 2);
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    network: agentRoutes({
      [`POST ${API}/api/v1/agent/chat/stream`]: {
        headers: SSE_HEADERS,
        body: full.slice(0, cut1),
        parts: [
          { body: full.slice(cut1, cut2), delay: 20 },
          { body: full.slice(cut2), delay: 20 },
        ],
      },
    }),
  });
  await app.press("label:策略问股");
  await app.waitFor("分析策略");
  await app.type("label:策略问股输入", "看看茅台实时价格");
  await app.press("label:发送问题");
  await app.waitFor("均线多头排列。");
  const text = app.texts().join(" ").replace(/\s+/g, " ");
  expect(text).toContain("工具调用");
  expect(text).toContain("get_realtime_quote");
  expect(text).toContain("已完成");
  expect(text).toContain('{"code":"600519"}');
  expect(text).toContain("贵州茅台 最新价 1728.00");
  expect(text).toContain("会话 sess-stream");
});

test("renders an A2UI activity surface inside the assistant turn", async () => {
  const surface = {
    version: "1.0",
    createSurface: {
      surfaceId: "s_agent",
      catalogId: "https://a2ui.org/specification/v1_0/catalogs/basic/catalog.json",
      dataModel: {
        title: "回测结果卡片",
        summary: "年化收益 12.5%",
        strategy: "多头趋势",
        stock: "600519",
        backend: "openai/gpt-4o-mini",
        tokens: "Tokens: 12 in / 24 out / 36 total",
      },
      components: [
        { id: "root", component: "Column", children: ["t_title", "t_summary", "t_strategy", "t_backend", "t_tokens"] },
        { id: "t_title", component: "Text", text: { "@path": "/title" }, variant: "body" },
        { id: "t_summary", component: "Text", text: { "@path": "/summary" }, variant: "caption" },
        { id: "t_strategy", component: "Text", text: { "@path": "/strategy" }, variant: "caption" },
        { id: "t_backend", component: "Text", text: { "@path": "/backend" }, variant: "caption" },
        { id: "t_tokens", component: "Text", text: { "@path": "/tokens" }, variant: "caption" },
      ],
    },
  };
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    network: agentRoutes({
      [`POST ${API}/api/v1/agent/chat/stream`]: {
        headers: SSE_HEADERS,
        body: sseBody([
          { type: "RUN_STARTED", threadId: "sess-a2ui", runId: "r-3" },
          { type: "ACTIVITY_SNAPSHOT", messageId: "m-4", activityType: "a2ui", content: surface, replace: true },
          { type: "RUN_FINISHED", threadId: "sess-a2ui", runId: "r-3" },
        ]),
      },
    }),
  });
  await app.press("label:策略问股");
  await app.waitFor("分析策略");
  await app.type("label:策略问股输入", "生成回测卡片");
  await app.press("label:发送问题");
  await app.waitFor("回测结果卡片");
  const text = app.texts().join(" ").replace(/\s+/g, " ");
  expect(text).toContain("年化收益 12.5%");
  expect(text).toContain("方向 多头趋势");
  expect(text).toContain("模型 gpt-4o-mini");
  expect(text).toContain("Token 输入 12 / 输出 24 / 合计 36");
  expect(text).not.toContain("Tokens:");
  expect(text).toContain("会话 sess-a2ui");
});

test("falls back to a plain JSON ChatResponse when the agent stream is not SSE", async () => {
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    network: agentRoutes({
      [`POST ${API}/api/v1/agent/chat/stream`]: {
        body: {
          success: true,
          content: "JSON 回退：趋势仍然向上。",
          session_id: "sess-json",
          error: null,
          session_state_version: 1,
          session_generation: "g-json",
          session_state: { selected_skill_ids: null },
        },
      },
    }),
  });
  await app.press("label:策略问股");
  await app.waitFor("分析策略");
  await app.type("label:策略问股输入", "分析 600519");
  await app.press("label:发送问题");
  await app.waitFor("JSON 回退：趋势仍然向上。");
  expect(app.texts().join(" ")).toContain("会话 sess-json");
});

test("shows the unavailable alert and error when the agent stream answers 503", async () => {
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    network: agentRoutes({
      [`POST ${API}/api/v1/agent/chat/stream`]: {
        status: 503,
        body: { error: "service_unavailable", message: "no LLM provider configured" },
      },
    }),
  });
  await app.press("label:策略问股");
  await app.waitFor("分析策略");
  await app.type("label:策略问股输入", "分析 600519");
  await app.press("label:发送问题");
  await app.waitFor("尚未配置 LLM Provider");
  expect(app.texts().join(" ")).not.toContain("策略问股不可用 · 暂不可用");
});

test("opens an existing agent chat session and restores its messages", async () => {
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    network: agentRoutes({
      [`GET ${API}/api/v1/agent/chat/sessions/sess-1`]: {
        body: {
          session_id: "sess-1",
          messages: [
            { role: "user", content: "茅台的趋势如何？" },
            { role: "assistant", content: "当前处于上升通道，注意量能变化。" },
          ],
          session_state: { selected_skill_ids: ["chan_theory"] },
          active_stock_context: null,
          session_state_version: 3,
          session_generation: "g-3",
        },
      },
    }),
  });
  await app.press("label:策略问股");
  await app.waitFor("茅台趋势分析");
  await app.press("label:打开会话 茅台趋势分析");
  await app.waitFor("当前处于上升通道，注意量能变化。");
  const text = app.texts().join(" ").replace(/\s+/g, " ");
  expect(text).toContain("茅台的趋势如何？");
  expect(text).toContain("当前策略：缠论结构");
});

test("deletes an agent chat session", async () => {
  let deleted = "";
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    network: agentRoutes({
      [`DELETE ${API}/api/v1/agent/chat/sessions/sess-2`]: () => {
        deleted = "sess-2";
        return { body: { deleted: 1 } };
      },
    }),
  });
  await app.press("label:策略问股");
  await app.waitFor("宁德时代风险");
  await app.press("label:删除会话 宁德时代风险");
  await app.waitFor("删除会话「宁德时代风险」？");
  await app.press("label:确认删除会话");
  await app.waitFor("会话已删除");
  expect(deleted).toBe("sess-2");
});

test("validates an empty agent chat message", async () => {
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    network: agentRoutes(),
  });
  await app.press("label:策略问股");
  await app.waitFor("分析策略");
  await app.press("label:发送问题");
  await app.waitFor("请输入股票代码或问题");
});

test("shows the disabled-plugin state when agent answers 503", async () => {
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    network: agentRoutes({
      [`GET ${API}/api/v1/agent/strategies`]: {
        status: 503,
        body: { error: "service_unavailable", message: "agent-core plugin is disabled" },
      },
    }),
  });
  await app.press("label:策略问股");
  await app.waitFor("策略问股不可用 · 暂不可用");
});

test("shows empty states when agent has no strategies or sessions", async () => {
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    network: agentRoutes({
      [`GET ${API}/api/v1/agent/strategies`]: { body: { strategies: [], default_strategy_id: "" } },
      [`GET ${API}/api/v1/agent/chat/sessions?limit=50`]: { body: { sessions: [] } },
    }),
  });
  await app.press("label:策略问股");
  await app.waitFor("暂无可用策略");
  await app.waitFor("暂无历史会话，发送第一条问题后会出现在这里。");
  await app.waitFor("开始新的策略对话");
});


test("creates and deletes custom agent strategies", async () => {
  let posted: Record<string, unknown> | null = null;
  let deleted = "";
  const customStrategy = {
    id: "my_ma_strategy",
    name: "我的均线策略",
    description: "用户自定义策略说明",
    category: "自定义",
    source: "custom",
  };
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    network: agentRoutes({
      [`GET ${API}/api/v1/agent/strategies`]: {
        body: { strategies: [agentStrategies[0], customStrategy], default_strategy_id: "bull_trend" },
      },
      [`POST ${API}/api/v1/agent/strategies`]: (request: { body: string }) => {
        posted = JSON.parse(request.body);
        return { status: 201, body: customStrategy };
      },
      [`DELETE ${API}/api/v1/agent/strategies/${encodeURIComponent("my_ma_strategy")}`]: () => {
        deleted = "my_ma_strategy";
        return { body: { deleted: 1 } };
      },
    }),
  });
  await app.press("label:策略问股");
  await app.waitFor("我的均线策略");
  const initial = app.texts().join(" ");
  expect(initial).toContain("自定义");
  expect(initial).toContain("内置");
  await app.press("label:新增自定义策略");
  await app.press("label:高级配置");
  await app.waitFor("策略 YAML");
  await app.type("label:策略名称", "新自定义策略");
  await app.type("label:策略 YAML", "name: new_custom_strategy");
  await app.press("label:保存自定义策略");
  await app.waitFor("自定义策略已创建");
  expect((posted as Record<string, unknown> | null)?.name).toBe("新自定义策略");
  expect((posted as Record<string, unknown> | null)?.yaml).toContain("new_custom_strategy");
  await app.press("label:删除策略 我的均线策略");
  await app.waitFor("删除策略「我的均线策略」？");
  await app.press("label:确认删除策略");
  await app.waitFor("策略已删除");
  expect(deleted).toBe("my_ma_strategy");
});

test("exports the active agent session as markdown", async () => {
  let exported = false;
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    network: agentRoutes({
      [`GET ${API}/api/v1/agent/chat/sessions/sess-1`]: {
        body: {
          session_id: "sess-1",
          messages: [
            { role: "user", content: "茅台的趋势如何？" },
            { role: "assistant", content: "当前处于上升通道。" },
          ],
          session_state: { selected_skill_ids: ["bull_trend"] },
        },
      },
      [`GET ${API}/api/v1/agent/chat/sessions/sess-1/export?format=markdown`]: () => {
        exported = true;
        return {
          headers: { "content-type": "text/markdown; charset=utf-8" },
          body: "# 策略问股会话\n\n- 用户：茅台的趋势如何？\n- 助手：当前处于上升通道。",
        };
      },
    }),
  });
  await app.press("label:策略问股");
  await app.waitFor("茅台趋势分析");
  await app.press("label:打开会话 茅台趋势分析");
  await app.waitFor("当前处于上升通道。");
  await app.press("label:导出会话 Markdown");
  await app.waitFor("# 策略问股会话");
  expect(exported).toBe(true);
  expect(app.texts().join(" ")).toContain("当前处于上升通道。");
});

test("runs an agent background run and polls until done", async () => {
  let posted: Record<string, unknown> | null = null;
  let polls = 0;
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    network: agentRoutes({
      [`POST ${API}/api/v1/agent/runs`]: (request: { body: string }) => {
        posted = JSON.parse(request.body);
        return {
          status: 202,
          body: { run_id: "run-bg", session_id: "sess-bg", status: "queued" },
        };
      },
      [`GET ${API}/api/v1/agent/runs/run-bg`]: () => {
        polls += 1;
        return {
          body:
            polls < 2
              ? { run_id: "run-bg", session_id: "sess-bg", status: "running" }
              : {
                  run_id: "run-bg",
                  session_id: "sess-bg",
                  status: "succeeded",
                  content: "后台分析完成：均线多头。",
                },
        };
      },
    }),
  });
  await app.press("label:策略问股");
  await app.waitFor("分析策略");
  await app.type("label:策略问股输入", "后台分析 600519");
  await app.press("label:后台执行");
  await app.waitFor("后台分析完成：均线多头。");
  expect(polls).toBeGreaterThanOrEqual(2);
  expect((posted as Record<string, unknown> | null)?.message).toBe("后台分析 600519");
  expect(app.texts().join(" ")).toContain("会话 sess-bg");
});

test("orchestrates multiple agent roles and shows rounds plus synthesis", async () => {
  let posted: Record<string, unknown> | null = null;
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    network: agentRoutes({
      [`POST ${API}/api/v1/agent/orchestrate`]: (request: { body: string }) => {
        posted = JSON.parse(request.body);
        return {
          body: {
            synthesis: "综合结论：趋势偏多但需控制仓位。",
            rounds: [
              { role: "多头研究员", content: "均线多头排列。" },
              { role: "空头研究员", content: "估值偏高。" },
            ],
            session_id: "sess-orch",
          },
        };
      },
    }),
  });
  await app.press("label:策略问股");
  await app.waitFor("分析策略");
  await app.press("label:多角色编排");
  await app.type("label:策略问股输入", "多角色分析 600519");
  await app.press("label:发送问题");
  await app.waitFor("综合结论：趋势偏多但需控制仓位。");
  const text = app.texts().join(" ");
  expect(text).toContain("多头研究员");
  expect(text).toContain("均线多头排列。");
  expect(text).toContain("空头研究员");
  expect(text).toContain("估值偏高。");
  expect((posted as Record<string, unknown> | null)?.message).toBe("多角色分析 600519");
  expect(text).toContain("会话 sess-orch");
});

// ---------------------------------------------------------------------------
// 组件画廊（内部开发页，已从主导航移除）
// ---------------------------------------------------------------------------

test("keeps the internal component gallery out of the main navigation", async () => {
  const app = await open("./App.tsx", { width: 1440, height: 900 });
  await app.waitFor("今日概览");
  const text = app.texts().join(" ");
  expect(text).not.toContain("组件画廊");
});

// ---------------------------------------------------------------------------
// Token 用量（usage-core）
// ---------------------------------------------------------------------------

const usageSummary = {
  period: "today",
  from_date: "2026-12-30",
  to_date: "2026-12-30",
  total_calls: 5,
  total_prompt_tokens: 1200,
  total_completion_tokens: 800,
  total_tokens: 2000,
  by_call_type: [
    { call_type: "analysis", calls: 3, prompt_tokens: 800, completion_tokens: 500, total_tokens: 1300 },
  ],
  by_model: [
    {
      model: "gpt-4o-mini",
      calls: 5,
      prompt_tokens: 1200,
      completion_tokens: 800,
      total_tokens: 2000,
      max_total_tokens: 620,
    },
  ],
};

const usageDashboard = {
  ...usageSummary,
  recent_calls: [
    {
      id: 1,
      called_at: "2026-12-31T05:22:43Z",
      call_type: "analysis",
      model: "gpt-4o-mini",
      provider: "openai",
      stock_code: "600519",
      prompt_tokens: 300,
      completion_tokens: 180,
      total_tokens: 480,
      latency_ms: 420,
      status: "success",
      error_code: null,
    },
    {
      id: 2,
      called_at: "2026-12-31T05:20:00Z",
      call_type: "agent",
      model: "gpt-4o-mini",
      provider: "openai",
      stock_code: null,
      prompt_tokens: 0,
      completion_tokens: 0,
      total_tokens: 0,
      latency_ms: 120,
      status: "error",
      error_code: "transport_error",
    },
  ],
};

function usageRoutes(overrides: Record<string, unknown> = {}) {
  return {
    [`GET ${API}/api/v1/usage/summary?period=today`]: { body: usageSummary },
    [`GET ${API}/api/v1/usage/dashboard?period=today&limit=20`]: { body: usageDashboard },
    ...overrides,
  };
}

test("loads usage summary, models and recent calls from the API", async () => {
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    network: usageRoutes(),
  });
  await app.press("label:Token 用量");
  await app.waitFor("gpt-4o-mini");
  const text = app.texts().join(" ").replace(/\s+/g, " ");
  expect(text).toContain("2,000");
  expect(text).toContain("1,200");
  expect(text).toContain("800");
  expect(text).toContain("共 1 个");
  expect(text).toContain("个股分析");
  expect(text).toContain("OpenAI");
  expect(text).toContain("480 Token");
  expect(text).not.toContain("analysis");
  expect(text).not.toContain("Tokens");
  expect(text).toContain("420 ms");
  // Calls are displayed in the user's local timezone, including on UTC CI runners.
  const calledAt = new Date(usageDashboard.recent_calls[0].called_at);
  const pad = (n: number) => String(n).padStart(2, "0");
  const localCalledAt = `${calledAt.getFullYear()}-${pad(calledAt.getMonth() + 1)}-${pad(calledAt.getDate())} ${pad(calledAt.getHours())}:${pad(calledAt.getMinutes())}:${pad(calledAt.getSeconds())}`;
  expect(text).toContain(localCalledAt);
  expect(text).toContain("600519");
  expect(text).toContain("成功");
  expect(text).toContain("失败原因：网络连接失败");
  expect(text).not.toContain("transport_error");
  const now = new Date();
  const localToday = `${now.getFullYear()}-${String(now.getMonth() + 1).padStart(2, "0")}-${String(now.getDate()).padStart(2, "0")}`;
  expect(text).toContain(`${localToday} 至 ${localToday}`);
  expect(text).not.toContain("2026-12-30 至 2026-12-30");
});

test("shows the usage empty state", async () => {
  const emptySummary = {
    ...usageSummary,
    total_calls: 0,
    total_prompt_tokens: 0,
    total_completion_tokens: 0,
    total_tokens: 0,
    by_call_type: [],
    by_model: [],
  };
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    network: usageRoutes({
      [`GET ${API}/api/v1/usage/summary?period=today`]: { body: emptySummary },
      [`GET ${API}/api/v1/usage/dashboard?period=today&limit=20`]: {
        body: { ...emptySummary, recent_calls: [] },
      },
    }),
  });
  await app.press("label:Token 用量");
  await app.waitFor("暂无用量记录");
  expect(app.texts()).toContain("暂无用量记录");
});

test("shows the disabled state when usage answers 503", async () => {
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    network: usageRoutes({
      [`GET ${API}/api/v1/usage/summary?period=today`]: {
        status: 503,
        body: { error: "service_unavailable", message: "usage-core plugin is disabled" },
      },
    }),
  });
  await app.press("label:Token 用量");
  await app.waitFor("Token 用量不可用 · 暂不可用");
  expect(app.texts().join(" ")).toContain("用量统计暂不可用，请稍后重试");
});

// ---------------------------------------------------------------------------
// 设置：通知渠道、LLM 与数据源、旧数据导入
// ---------------------------------------------------------------------------

function settingsBaseRoutes(overrides: Record<string, unknown> = {}) {
  return {
    [`GET ${API}/api/health`]: {
      body: { status: "ok", timestamp: "2026-12-30T10:00:00Z", version: "0.1.0", uptime_seconds: 120 },
    },
    [`GET ${API}/api/v1/auth/status`]: {
      body: {
        authEnabled: false,
        loggedIn: false,
        passwordSet: false,
        passwordChangeable: false,
        setupState: "no_password",
      },
    },
    [`GET ${API}/api/auth/status`]: {
      body: {
        authEnabled: false,
        loggedIn: false,
        passwordSet: false,
        passwordChangeable: false,
        setupState: "no_password",
      },
    },
    ...overrides,
  };
}

test("lists notify channels and sends a test notification", async () => {
  let posted: Record<string, unknown> | null = null;
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    network: settingsBaseRoutes({
      [`GET ${API}/api/v1/notify/channels`]: {
        body: {
          channels: [
            { id: "wecom", display_name: "企业微信机器人", configured: true },
            { id: "email", display_name: null, configured: false },
          ],
        },
      },
      [`POST ${API}/api/v1/notify/test`]: (request: { body: string }) => {
        posted = JSON.parse(request.body);
        return {
          body: {
            delivered: true,
            suppressed: null,
            attempts: [
              { channel: "wecom", success: true, error_code: null, retryable: false, attempts: 1, diagnostics: null },
            ],
          },
        };
      },
    }),
  });
  await app.press("label:系统设置");
  await app.press("role:tab[通知渠道]");
  await app.waitFor("企业微信机器人");
  const listText = app.texts().join(" ").replace(/\s+/g, " ");
  expect(listText).toContain("已配置");
  expect(listText).toContain("未配置");
  expect(listText).toContain("邮件");
  await app.press("label:发送测试 企业微信机器人");
  await app.waitFor("企业微信机器人 · 测试通知已被渠道接受（不代表收件人已收到）");
  expect(app.texts().join(" ")).toContain("渠道已接受");
  const body = posted as Record<string, unknown> | null;
  expect(body?.channel).toBe("wecom");
  expect(typeof body?.title).toBe("string");
  expect(body?.content).toBe("这是一条来自股票智能分析的测试通知。");
});

test("shows the disabled notify state on 503", async () => {
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    network: settingsBaseRoutes({
      [`GET ${API}/api/v1/notify/channels`]: {
        status: 503,
        body: { error: "service_unavailable", message: "notify-core plugin is disabled" },
      },
    }),
  });
  await app.press("label:系统设置");
  await app.press("role:tab[通知渠道]");
  await app.waitFor("通知渠道不可用 · 暂不可用");
});

test("shows LLM models, agent status and market plugin states", async () => {
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    network: settingsBaseRoutes({
      [`GET ${API}/api/v1/agent/status`]: {
        body: {
          backend: "llm-core",
          available: true,
          experimental: false,
          version: "0.1.0",
          error_code: null,
          message: "1 provider(s) ready",
        },
      },
      [`GET ${API}/api/v1/agent/models`]: {
        body: {
          models: [
            {
              deployment_id: "openai:gpt-4o-mini",
              model: "gpt-4o-mini",
              provider: "openai",
              source: "openai",
              api_base: "https://api.openai.com/v1",
              is_primary: true,
              is_fallback: false,
            },
          ],
        },
      },
      [`GET ${API}/api/v1/plugins`]: {
        body: {
          statuses: [
            {
              id: "market.tencent",
              name: "腾讯行情",
              version: "0.1.0",
              state: "running",
              enabled: true,
              capabilities: [],
              requires: [],
              provides: ["market.provider"],
              providers: ["quote", "history"],
            },
            {
              id: "llm-core",
              name: "LLM Core",
              version: "0.1.0",
              state: "running",
              enabled: true,
              capabilities: [],
              requires: [],
              provides: ["llm.service"],
            },
          ],
          startup_order: [],
        },
      },
    }),
  });
  await app.press("label:系统设置");
  await app.press("role:tab[LLM 与数据源]");
  await app.waitFor("GPT-4o mini");
  const text = app.texts().join(" ").replace(/\s+/g, " ");
  expect(text).toContain("LLM 服务");
  expect(text).toContain("可用");
  expect(text).toContain("1 个 LLM 服务可用");
  expect(text).toContain("主模型");
  expect(text).toContain("服务商：OpenAI");
  expect(text).toContain("腾讯行情");
  expect(text).toContain("运行中");
  expect(text).toContain("实时行情");
  expect(text).not.toContain("LLM Core");
  expect(text).not.toContain("openai:gpt-4o-mini");
});

test("runs the legacy import wizard: scan, validate, apply", async () => {
  let validateBody: Record<string, unknown> | null = null;
  let applyBody: Record<string, unknown> | null = null;
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    network: settingsBaseRoutes({
      [`GET ${API}/api/v1/system/config/legacy-import/scan?path=legacy`]: {
        body: {
          source_path: "/home/user/.daily_stock_analysis",
          exists: true,
          items: [
            {
              kind: "env",
              path: "/home/user/.daily_stock_analysis/.env",
              found: true,
              summary: "检测到 12 项配置",
              details: ["LLM_PROVIDER=openai", "SCHEDULER_ENABLED=true"],
            },
            {
              kind: "database",
              path: "/home/user/.daily_stock_analysis/stock_analysis.db",
              found: false,
              summary: "未找到 SQLite 数据库",
            },
          ],
        },
      },
      [`POST ${API}/api/v1/system/config/legacy-import/validate`]: (request: { body: string }) => {
        validateBody = JSON.parse(request.body);
        return {
          body: {
            valid: true,
            issues: [],
            will_import: { watchlist: 3, llm_provider: "openai", settings: true },
          },
        };
      },
      [`POST ${API}/api/v1/system/config/legacy-import/apply`]: (request: { body: string }) => {
        applyBody = JSON.parse(request.body);
        return {
          body: {
            imported: { watchlist: 3, settings: 4 },
            skipped: ["oauth"],
            backup_path: "/tmp/backup-20261230",
          },
        };
      },
    }),
  });
  await app.press("label:系统设置");
  await app.press("role:tab[旧数据导入]");
  await app.waitFor("旧版工作区路径");
  await app.type("label:旧版工作区路径", "legacy");
  await app.press("label:扫描旧数据");
  await app.waitFor("检测到 12 项配置");
  let text = app.texts().join(" ").replace(/\s+/g, " ");
  expect(text).toContain("已发现");
  expect(text).toContain("LLM_PROVIDER=openai");
  expect(text).toContain("未找到 SQLite 数据库");

  await app.press("label:校验旧数据导入");
  await app.waitFor("可以导入");
  text = app.texts().join(" ").replace(/\s+/g, " ");
  expect(text).toContain("自选股票");
  expect(text).toContain("openai");
  const validate = validateBody as Record<string, unknown> | null;
  expect(validate?.path).toBe("/home/user/.daily_stock_analysis");
  expect(validate?.kinds).toEqual(["env", "database", "strategies", "oauth"]);

  await app.press("label:确认导入旧数据");
  await app.waitFor("role:alertdialog");
  await app.press("label:最终确认旧数据导入");
  await app.waitFor("旧数据导入完成");
  text = app.texts().join(" ").replace(/\s+/g, " ");
  expect(text).toContain("/tmp/backup-20261230");
  expect(text).toContain("登录凭据");
  const apply = applyBody as Record<string, unknown> | null;
  expect(apply?.path).toBe("/home/user/.daily_stock_analysis");
  expect(apply?.kinds).toEqual(["env", "database", "strategies", "oauth"]);
  expect(apply?.confirm).toBe(true);
});

test("shows legacy import scan errors inline", async () => {
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    network: settingsBaseRoutes({
      [`GET ${API}/api/v1/system/config/legacy-import/scan`]: {
        status: 404,
        body: { error: "not_found", message: "legacy import endpoint is not available" },
      },
    }),
  });
  await app.press("label:系统设置");
  await app.press("role:tab[旧数据导入]");
  await app.waitFor("旧版工作区路径");
  await app.press("label:扫描旧数据");
  await app.waitFor("扫描失败");
  expect(app.texts().join(" ")).toContain("操作失败，请稍后重试");
  expect(app.texts().join(" ")).not.toContain("not_found");
});

// ---------------------------------------------------------------------------
// Round A: real-client QA fixes
// ---------------------------------------------------------------------------

test("edits an alert rule with prefilled values and PATCHes the existing rule", async () => {
  let patched: Record<string, unknown> | null = null;
  let created = 0;
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    network: alertRoutes({
      [`PATCH ${API}/api/v1/alerts/rules/7`]: (request: { body: string }) => {
        patched = JSON.parse(request.body);
        return { body: { ...alertRule, name: "茅台跌破 1600" } };
      },
      [`POST ${API}/api/v1/alerts/rules`]: () => {
        created += 1;
        return { status: 201, body: alertRule };
      },
    }),
  });
  await app.press("label:提醒");
  await app.waitFor("茅台跌破 1600");
  await app.press("label:编辑 茅台跌破 1600");
  await app.waitFor("编辑提醒规则");
  await app.waitFor("保存修改");
  await app.press("保存修改");
  await app.waitFor("提醒规则已更新");
  expect(created).toBe(0);
  const body = patched as Record<string, unknown> | null;
  expect(body?.name).toBe("茅台跌破 1600");
  expect(body?.target).toBe("600519");
  expect(body?.alert_type).toBe("price_cross");
  expect((body?.parameters as Record<string, unknown> | undefined)?.price).toBe(1600);
});

test("creates a MACD alert with distinct fast, slow and signal periods", async () => {
  let posted: Record<string, unknown> | null = null;
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    network: alertRoutes({
      [`POST ${API}/api/v1/alerts/rules`]: (request: { body: string }) => {
        posted = JSON.parse(request.body);
        return {
          status: 201,
          body: {
            ...alertRule,
            id: 9,
            name: "MACD 金叉",
            alert_type: "macd_cross",
            parameters: { direction: "bullish_cross", fast_period: 12, slow_period: 26, signal_period: 9 },
          },
        };
      },
    }),
  });
  await app.press("label:提醒");
  await app.waitFor("茅台跌破 1600");
  await app.press("新建提醒规则");
  await app.type("label:规则名称", "MACD 金叉");
  await app.type("label:提醒目标", "600519");
  await app.press("label:提醒类型");
  await app.press("MACD 交叉");
  await app.waitFor("慢线周期");
  await app.press("创建规则");
  await app.waitFor("提醒规则已创建");
  const body = posted as Record<string, unknown> | null;
  expect(body?.alert_type).toBe("macd_cross");
  const parameters = body?.parameters as Record<string, unknown> | undefined;
  expect(parameters?.fast_period).toBe(12);
  expect(parameters?.slow_period).toBe(26);
  expect(parameters?.signal_period).toBe(9);
});

test("validates MACD fast period smaller than slow period in Chinese", async () => {
  let created = 0;
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    network: alertRoutes({
      [`POST ${API}/api/v1/alerts/rules`]: () => {
        created += 1;
        return { status: 201, body: alertRule };
      },
    }),
  });
  await app.press("label:提醒");
  await app.waitFor("茅台跌破 1600");
  await app.press("新建提醒规则");
  await app.type("label:规则名称", "MACD 无效");
  await app.type("label:提醒目标", "600519");
  await app.press("label:提醒类型");
  await app.press("MACD 交叉");
  await app.waitFor("慢线周期");
  await app.clear("label:周期");
  await app.type("label:周期", "30");
  await app.press("创建规则");
  await app.waitFor("快线周期必须小于慢线周期");
  expect(created).toBe(0);
});

test("shows real camelCase uptime and changes the admin password", async () => {
  let changed: Record<string, unknown> | null = null;
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    network: settingsBaseRoutes({
      [`GET ${API}/api/health`]: {
        body: { status: "ok", timestamp: "2026-12-30T10:00:00Z", version: "0.1.0", uptimeSeconds: 3660 },
      },
      [`POST ${API}/api/v1/auth/change-password`]: (request: { body: string }) => {
        changed = JSON.parse(request.body);
        return { status: 204 };
      },
      [`GET ${API}/api/v1/auth/status`]: {
        body: {
          authEnabled: true,
          loggedIn: true,
          passwordSet: true,
          passwordChangeable: true,
          setupState: "enabled",
        },
      },
      [`GET ${API}/api/auth/status`]: {
        body: {
          authEnabled: true,
          loggedIn: true,
          passwordSet: true,
          passwordChangeable: true,
          setupState: "enabled",
        },
      },
    }),
  });
  await app.press("label:系统设置");
  await app.waitFor("1 时 1 分 0 秒");
  await app.type("label:当前密码", "old-secret");
  await app.type("label:新密码", "new-secret");
  await app.type("label:确认新密码", "new-secret");
  await app.press("label:修改密码");
  await app.waitFor("管理员密码已修改");
  const body = changed as Record<string, unknown> | null;
  expect(body?.currentPassword).toBe("old-secret");
  expect(body?.newPassword).toBe("new-secret");
  expect(body?.newPasswordConfirm).toBe("new-secret");
});

test("sets the initial admin password when auth is enabled without a password", async () => {
  let settingsBody: Record<string, unknown> | null = null;
  let loginBody: Record<string, unknown> | null = null;
  let passwordSet = false;
  let loggedIn = false;
  const adminStatus = () => ({
    authEnabled: true,
    loggedIn,
    passwordSet,
    passwordChangeable: true,
    setupState: "enabled",
  });
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    network: settingsBaseRoutes({
      [`GET ${API}/api/v1/auth/status`]: () => ({ body: adminStatus() }),
      [`GET ${API}/api/auth/status`]: () => ({ body: adminStatus() }),
      [`POST ${API}/api/v1/auth/settings`]: (request: { body: string }) => {
        settingsBody = JSON.parse(request.body);
        passwordSet = true;
        return {
          body: {
            authEnabled: true,
            loggedIn: false,
            passwordSet: true,
            passwordChangeable: true,
            setupState: "enabled",
          },
        };
      },
      [`POST ${API}/api/auth/login`]: (request: { body: string }) => {
        loginBody = JSON.parse(request.body);
        loggedIn = true;
        return { body: { ok: true, authEnabled: true } };
      },
    }),
  });
  await app.waitFor("设置管理员密码");
  await app.type("label:管理员密码", "setup-secret");
  await app.type("label:确认密码", "setup-secret");
  await app.press("label:设置管理员密码");
  await app.waitFor("管理员密码已设置，登录成功");
  await app.waitFor("今日概览");
  expect(app.texts().join(" ")).not.toContain("当前会话已通过登录验证");
  const settings = settingsBody as Record<string, unknown> | null;
  expect(settings?.authEnabled).toBe(true);
  expect(settings?.password).toBe("setup-secret");
  expect(settings?.passwordConfirm).toBe("setup-secret");
  const loginPayload = loginBody as Record<string, unknown> | null;
  expect(loginPayload?.password).toBe("setup-secret");
});

test("explains missing LLM provider instead of claiming the agent plugin is disabled", async () => {
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    network: agentRoutes({
      [`POST ${API}/api/v1/agent/chat/stream`]: {
        status: 503,
        body: {
          error: "service_unavailable",
          message: "no configured LLM provider for agent-core (set OPENAI_API_KEY, …)",
        },
      },
    }),
  });
  await app.press("label:策略问股");
  await app.waitFor("分析策略");
  await app.type("label:策略问股输入", "分析 600519");
  await app.press("label:发送问题");
  await app.waitFor("尚未配置 LLM Provider");
  expect(app.texts().join(" ")).not.toContain("策略问股不可用 · 暂不可用");
});

test("shows a clear Chinese message when a saved screening view name conflicts", async () => {
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    network: screeningRoutes({
      [`POST ${API}/api/v1/screening/views`]: {
        status: 409,
        body: { error: "conflict", message: "saved view with this name already exists" },
      },
    }),
  });
  await app.press("label:智能选股");
  await app.waitFor("保存的视图");
  await app.press("label:展开保存的视图");
  await app.type("label:视图名称", "重复视图");
  await app.press("label:保存当前视图");
  await app.waitFor("已存在同名视图，请更换名称后重试");
});

test("localizes legacy import details, issues and skipped items", async () => {
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    network: settingsBaseRoutes({
      [`GET ${API}/api/v1/system/config/legacy-import/scan?path=legacy`]: {
        body: {
          source_path: "/home/user/.daily_stock_analysis",
          exists: true,
          items: [
            {
              kind: "env",
              path: "/home/user/.daily_stock_analysis/.env",
              found: true,
              summary: "检测到 2 项配置",
              details: ["LLM_PROVIDER=openai"],
            },
          ],
        },
      },
      [`POST ${API}/api/v1/system/config/legacy-import/validate`]: {
        body: {
          valid: true,
          issues: ["strategies: no custom strategy store is attached; 1 file(s) will be skipped on apply"],
          will_import: { watchlist: 3, llm_provider: "openai", settings: true },
        },
      },
      [`POST ${API}/api/v1/system/config/legacy-import/apply`]: {
        body: {
          imported: { watchlist: 3, settings: 4, strategies: [], oauth_tokens: [] },
          skipped: ["oauth"],
          backup_path: "/tmp/backup-20261230",
        },
      },
    }),
  });
  await app.press("label:系统设置");
  await app.press("role:tab[旧数据导入]");
  await app.waitFor("旧版工作区路径");
  await app.type("label:旧版工作区路径", "legacy");
  await app.press("label:扫描旧数据");
  await app.waitFor("检测到 2 项配置");
  await app.press("label:校验旧数据导入");
  await app.waitFor("可以导入");
  let text = app.texts().join(" ").replace(/\s+/g, " ");
  expect(text).toContain("策略：当前版本未接入自定义策略仓库");
  expect(text).toContain("自选股票");
  expect(text).toContain("LLM 服务商");
  expect(text).toContain("openai");
  expect(text).not.toContain("no custom strategy store");
  expect(text).not.toContain("watchlist");
  await app.press("label:确认导入旧数据");
  await app.waitFor("role:alertdialog");
  await app.press("label:最终确认旧数据导入");
  await app.waitFor("旧数据导入完成");
  text = app.texts().join(" ").replace(/\s+/g, " ");
  expect(text).toContain("登录凭据");
  expect(text).toContain("已跳过");
  expect(text).not.toContain("oauth");
});

// ---------------------------------------------------------------------------
// Round B：系统配置/运维、数据中心、任务历史、深度研究、持仓与选股动作
// ---------------------------------------------------------------------------

const systemConfigFixture = {
  config_version: "v1",
  items: [{ key: "llm.model", value: "gpt-x", is_masked: false, raw_value_exists: true }],
  values: { "llm.model": "gpt-x" },
  schema: {
    fields: [
      { key: "llm.model", type: "string", required: true, secret: false, default: "", description: "LLM model" },
    ],
  },
};

const systemConfigSchemaFixture = {
  version: "v1",
  fields: [
    { key: "llm.model", type: "string", required: true, secret: false, default: "", description: "LLM model" },
  ],
};

test("Round B: edits validates saves exports and imports system config", async () => {
  let validated: Record<string, unknown> | null = null;
  let saved: Record<string, unknown> | null = null;
  let imported: Record<string, unknown> | null = null;
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    storage: { [SERVER_BASE_KEY]: API },
    network: settingsBaseRoutes({
      [`GET ${API}/api/v1/system/config`]: { body: systemConfigFixture },
      [`GET ${API}/api/v1/system/config/schema`]: { body: systemConfigSchemaFixture },
      [`POST ${API}/api/v1/system/config/validate`]: (request: { body: string }) => {
        validated = JSON.parse(request.body);
        return { body: { valid: true, issues: [] } };
      },
      [`PUT ${API}/api/v1/system/config`]: (request: { body: string }) => {
        saved = JSON.parse(request.body);
        return {
          body: { config_version: "v2", updated_count: 1, reloaded: true, config: { "llm.model": "gpt-y" } },
        };
      },
      [`GET ${API}/api/v1/system/config/export`]: {
        body: { config_version: "v1", content: "LLM_MODEL=gpt-x", exported_at: "2026-12-30T10:00:00Z" },
      },
      [`POST ${API}/api/v1/system/config/import`]: (request: { body: string }) => {
        imported = JSON.parse(request.body);
        return { body: { config_version: "v3", imported_count: 1, reloaded: true } };
      },
    }),
  });
  await app.press("label:系统设置");
  await app.press("role:tab[系统配置]");
  await app.waitFor("llm.model");
  await app.clear("label:配置值 llm.model");
  await app.type("label:配置值 llm.model", "gpt-y");
  await app.press("label:校验系统配置");
  await app.waitFor("配置校验通过");
  const validatedBody = validated as Record<string, unknown> | null;
  const validatedItems = validatedBody?.items as { key: string; value: string }[] | undefined;
  expect(validatedItems?.[0]?.key).toBe("llm.model");
  expect(validatedItems?.[0]?.value).toBe("gpt-y");
  await app.press("label:保存系统配置");
  await app.waitFor("已保存 1 项配置。服务商及通知等配置可能需要重启服务端后生效。");
  const savedBody = saved as Record<string, unknown> | null;
  expect(savedBody?.config_version).toBe("v1");
  const savedItems = savedBody?.items as { key: string; value: string }[] | undefined;
  expect(savedItems?.[0]?.value).toBe("gpt-y");
  await app.press("label:导出系统配置");
  await app.waitFor("导出预览（所有值已隐藏，不能用作备份）");
  expect(app.texts().join(" ").includes("LLM_MODEL=gpt-x")).toBe(false);
  await app.type("label:导入配置内容", "llm.model=other");
  await app.press("label:导入系统配置");
  await app.waitFor("role:alertdialog");
  await app.press("label:最终确认配置导入");
  await app.waitFor("已导入 1 项配置");
  const importedBody = imported as Record<string, unknown> | null;
  expect(importedBody?.content).toBe("llm.model=other");
});

test("Round B: shows doctor, scheduler busy conflict and successful run", async () => {
  let calls = 0;
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    network: settingsBaseRoutes({
      [`GET ${API}/api/v1/system/doctor`]: {
        body: {
          generated_at: "2026-12-30T10:00:00Z",
          ok: true,
          storage: { path: "/data/dsa.db", migrations_applied: 5, integrity_ok: true },
          checks: [
            { id: "storage", status: "ok", message: "SQLite integrity check passed" },
            { id: "llm", status: "ok", message: "2 provider(s) ready" },
            { id: "watchlist", status: "warn", message: "0 watchlist symbol(s)" },
          ],
        },
      },
      [`GET ${API}/api/v1/system/scheduler/status`]: {
        body: {
          running: false,
          enabled: true,
          scheduler: "in-process",
          interval_minutes: 30,
          last_run_at: "2026-12-30T09:30:00Z",
          next_run_at: "2026-12-30T10:30:00Z",
          stats: {},
          last_error: null,
        },
      },
      [`POST ${API}/api/v1/system/scheduler/run-now`]: () => {
        calls += 1;
        if (calls === 1) {
          return {
            status: 409,
            body: { error: "scheduler_busy", message: "A scheduled analysis is already running", reason: "analysis_already_running" },
          };
        }
        return {
          body: {
            accepted: true,
            task_id: "task-run-1",
            started_at: "2026-12-30T10:00:00Z",
            finished_at: "2026-12-30T10:00:02Z",
            message: "analysis completed",
            stats: {},
            error: null,
            running: false,
          },
        };
      },
    }),
  });
  await app.press("label:系统设置");
  await app.press("role:tab[系统运维]");
  await app.waitFor("系统诊断");
  const text = app.texts().join(" ").replace(/\s+/g, " ");
  expect(text).toContain("整体正常");
  expect(text).toContain("数据库完整性检查通过");
  expect(text).toContain("2 个 LLM 服务可用");
  expect(text).toContain("暂无自选股票");
  expect(text).toContain("无数据");
  expect(text).not.toContain("/data/dsa.db");
  await app.press("label:展开存储详情");
  expect(app.texts().join(" ")).toContain("/data/dsa.db");
  expect(text).toContain("进程内");
  await app.press("label:立即运行一次");
  await app.waitFor("已有调度任务正在运行，请刷新状态后重试");
  await app.press("label:立即运行一次");
  await app.waitFor("调度任务已结束");
  expect(app.texts().join(" ")).toContain("task-run-1");
});

const dataOverviewFixture = {
  generated_at: "2026-12-30T10:00:00Z",
  providers: [{ id: "tencent", enabled: true, healthy: true, latency_ms: 12, last_error: null }],
  provider_order: ["tencent"],
  cache: { hits: 10, misses: 2 },
  datasets: [{ name: "daily_bars", rows: 1000, from_date: "2026-01-01", to_date: "2026-12-30" }],
  capabilities: { realtime_quote: true, daily_history: true, intraday: false, fundamentals: true, news: true, portfolio: true, screening: true, backtest: true },
};

const intelligenceSourceFixture = {
  id: 7,
  name: "财联社热门",
  source_type: "rss",
  url: "https://example.com/rss",
  enabled: true,
  scope_type: "market",
  market: "cn",
  last_status: "ok",
};

test("Round B: data overview, intelligence sources fetch search and sentiment", async () => {
  let created: Record<string, unknown> | null = null;
  let tested: Record<string, unknown> | null = null;
  let narrative: Record<string, unknown> | null = null;
  const now = new Date();
  const today = `${now.getFullYear()}-${String(now.getMonth() + 1).padStart(2, "0")}-${String(now.getDate()).padStart(2, "0")}`;
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    network: dataRoutes({
      [`GET ${API}/api/v1/data/overview`]: { body: dataOverviewFixture },
      [`GET ${API}/api/v1/data/capabilities`]: { body: dataOverviewFixture },
      [`GET ${API}/api/v1/intelligence/sources?page_size=50`]: {
        body: { items: [intelligenceSourceFixture], total: 1 },
      },
      [`GET ${API}/api/v1/intelligence/items?page_size=30`]: {
        body: {
          items: [
            {
              id: 11,
              source_id: 7,
              source_name: "财联社热门",
              source_type: "rss",
              title: "茅台发布年报",
              summary: "业绩稳健",
              url: "https://example.com/news/11",
              published_at: "2026-12-30T09:00:00Z",
              fetched_at: "2026-12-30T09:05:00Z",
              market: "cn",
            },
          ],
          total: 1,
        },
      },
      [`POST ${API}/api/v1/intelligence/sources/test`]: (request: { body: string }) => {
        tested = JSON.parse(request.body);
        return { body: { ok: true, source: { name: "测试源" }, fetched_count: 3, sample_items: [] } };
      },
      [`POST ${API}/api/v1/intelligence/sources`]: (request: { body: string }) => {
        created = JSON.parse(request.body);
        return { body: { ...intelligenceSourceFixture, id: 8, name: "测试源" } };
      },
      [`POST ${API}/api/v1/intelligence/sources/7/fetch`]: {
        body: { message: "fetched 2 items", fetched_count: 2, inserted_count: 1 },
      },
      [`GET ${API}/api/v1/intelligence/search?q=%E8%8C%85%E5%8F%B0`]: {
        body: {
          query: "茅台",
          provider: "search",
          count: 1,
          results: [
            { title: "茅台搜索命中", url: "https://example.com/s/1", snippet: "搜索结果摘要", source: "web", provider: "search", published_at: "2026-12-30T08:00:00Z" },
          ],
        },
      },
      [`GET ${API}/api/v1/market-sentiment/snapshots?end_date=${today}&limit=30`]: {
        body: {
          items: [
            {
              market: "cn",
              trade_date: "2026-12-30",
              quality_status: "ok",
              metrics: { advancing_count: 3000, declining_count: 1800, limit_up_count: 60, advancing_ratio: 0.62 },
              narrative: { analysis: "情绪偏暖" },
            },
          ],
        },
      },
      [`GET ${API}/api/v1/market-sentiment/trend?end_date=${today}&limit=30`]: {
        body: {
          end_date: "2026-12-30",
          window_sessions: 30,
          session_dates: ["2026-12-30"],
          missing_dates: [],
          items: [
            {
              trade_date: "2026-12-30",
              metrics: { advancing_count: 3000, declining_count: 1800, limit_up_count: 60 },
            },
          ],
        },
      },
      [`POST ${API}/api/v1/market-sentiment/narratives`]: (request: { body: string }) => {
        narrative = JSON.parse(request.body);
        return {
          body: {
            trade_date: "2026-12-30",
            narrative: { analysis: "生成的情绪分析", next_day_watch: "关注量能", risk_notes: "注意回落" },
            persisted: true,
          },
        };
      },
    }),
  });
  await app.press("label:数据中心");
  await app.press("role:tab[数据概览]");
  await app.waitFor("腾讯财经");
  const overviewText = app.texts().join(" ").replace(/\s+/g, " ");
  expect(overviewText).toContain("daily_bars");
  expect(overviewText).toContain("实时行情");
  expect(overviewText).toContain("10");

  await app.press("role:tab[情报]");
  await app.waitFor("财联社热门");
  await app.waitFor("茅台发布年报");
  const intelText = app.texts().join(" ").replace(/\s+/g, " ");
  expect(intelText).toContain("业绩稳健");
  await app.type("label:情报源名称", "测试源");
  await app.type("label:情报源 URL", "https://example.com/test");
  await app.press("label:测试情报源");
  await app.waitFor("连接测试成功，抓取到 3 条样例");
  const testedBody = tested as Record<string, unknown> | null;
  expect(testedBody?.name).toBe("测试源");
  await app.press("label:创建情报源");
  await app.waitFor("情报源已创建：测试源");
  const createdBody = created as Record<string, unknown> | null;
  expect(createdBody?.url).toBe("https://example.com/test");
  expect(createdBody?.source_type).toBe("rss");
  await app.press("label:抓取情报源 财联社热门");
  await app.waitFor("财联社热门 抓取完成：fetched 2 items");
  await app.type("label:情报搜索词", "茅台");
  await app.press("label:搜索情报");
  await app.waitFor("茅台搜索命中");
  expect(app.texts().join(" ")).toContain("搜索结果摘要");

  await app.press("role:tab[市场情绪]");
  await app.waitFor("情绪快照");
  await app.waitFor("情绪偏暖");
  const sentimentText = app.texts().join(" ").replace(/\s+/g, " ");
  expect(sentimentText).toContain("上涨 3000");
  expect(sentimentText).toContain("情绪趋势");
  await app.type("label:叙述交易日期", "2026-12-30");
  await app.type("label:情绪叙述文本", "市场情绪平稳");
  await app.press("label:生成情绪叙述");
  await app.waitFor("分析：生成的情绪分析");
  const narrativeBody = narrative as Record<string, unknown> | null;
  expect(narrativeBody?.trade_date).toBe("2026-12-30");
  expect(narrativeBody?.text).toBe("市场情绪平稳");
});

test("Round B: analysis tasks, flow, report markdown and market review", async () => {
  let review: Record<string, unknown> | null = null;
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    network: homeRoutes({
      [`GET ${API}/api/v1/analysis/tasks?limit=20`]: {
        body: {
          total: 1,
          tasks: [
            {
              task_id: "task-1",
              task_type: "stock_analysis",
              status: "completed",
              progress: 100,
              created_at: "2026-12-30T09:00:00Z",
            },
          ],
        },
      },
      [`GET ${API}/api/v1/analysis/status/task-1`]: {
        body: {
          task_id: "task-1",
          trace_id: "trace-1",
          kind: "analysis",
          task_type: "stock_analysis",
          status: "completed",
          progress: 100,
          message: "done",
          error: null,
          record_id: "1",
          result: {},
          flow: [],
        },
      },
      [`GET ${API}/api/v1/analysis/tasks/task-1/flow`]: {
        body: { task_id: "task-1", status: "completed", steps: [{ step: "fetch_quote", status: "completed" }] },
      },
      [`GET ${API}/api/v1/analysis/status/task-review`]: {
        body: { task_id: "task-review", status: "pending", progress: 0 },
      },
      [`GET ${API}/api/v1/analysis/tasks/task-review/flow`]: {
        body: { task_id: "task-review", status: "pending", steps: [] },
      },
      [`GET ${API}/api/v1/history/1`]: {
        body: {
          id: 1,
          stock_code: "600519",
          stock_name: "贵州茅台",
          operation_advice: "买入",
          sentiment_score: 75,
          analysis_summary: "趋势向好",
        },
      },
      [`GET ${API}/api/v1/history/1/markdown`]: {
        body: { content: "# 贵州茅台分析\n\n趋势向好，建议关注量能。" },
      },
      [`POST ${API}/api/v1/analysis/market-review`]: (request: { body: string }) => {
        review = JSON.parse(request.body);
        return { body: { task_id: "task-review", status: "pending", message: "accepted" } };
      },
    }),
  });
  await app.press("role:tab[分析任务]");
  await app.waitFor("task-1");
  await app.press("label:查看任务 task-1");
  await app.waitFor("· fetch_quote：已完成");
  const taskText = app.texts().join(" ").replace(/\s+/g, " ");
  expect(taskText).toContain("状态：已完成");
  expect(taskText).toContain("查看任务报告");
  await app.press("label:查看报告 1");
  await app.waitFor("text:贵州茅台分析");
  const reportText = app.texts().join(" ").replace(/\s+/g, " ");
  expect(reportText).toContain("趋势向好，建议关注量能。");
  expect(reportText).toContain("建议 买入");
  await app.type("label:市场复盘日期", "2026-12-29");
  await app.press("label:创建市场复盘");
  await app.waitFor("task-review");
  const reviewBody = review as Record<string, unknown> | null;
  expect(reviewBody?.region).toBe("cn");
  expect(reviewBody?.trade_date).toBe("2026-12-29");
});

test("Round B: agent skills list and deep research", async () => {
  let posted: Record<string, unknown> | null = null;
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    network: agentRoutes({
      [`GET ${API}/api/v1/agent/skills`]: {
        body: {
          skills: [
            { id: "research", name: "深度研究", description: "多步研究并汇总来源", category: "research", version: "1.0" },
          ],
          default_skill_id: "research",
        },
      },
      [`POST ${API}/api/v1/agent/research`]: (request: { body: string }) => {
        posted = JSON.parse(request.body);
        return {
          body: {
            success: true,
            content: "深度研究结论：估值合理，关注现金流。",
            sources: [{ title: "年报", url: "https://example.com/report" }],
            token_usage: 321,
          },
        };
      },
    }),
  });
  await app.press("label:策略问股");
  await app.waitFor("可用技能");
  await app.waitFor("多步研究并汇总来源");
  await app.press("label:切换到深度研究");
  await app.waitFor("开始深度研究");
  await app.type("label:深度研究问题", "分析 600519 的估值与风险");
  await app.type("label:深度研究股票代码", "600519");
  await app.press("label:开始深度研究");
  await app.waitFor("深度研究结论：估值合理，关注现金流。");
  expect(app.texts().join(" ")).toContain("年报 — https://example.com/report");
  const body = posted as Record<string, unknown> | null;
  expect(body?.question).toBe("分析 600519 的估值与风险");
  expect(body?.stock_code).toBe("600519");
});

test("Round B: portfolio FX refresh and position analysis", async () => {
  let analyzed: Record<string, unknown> | null = null;
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    network: portfolioRoutes({
      [`POST ${API}/api/v1/portfolio/fx/refresh`]: {
        body: {
          as_of: "2026-12-30",
          account_count: 1,
          refresh_enabled: true,
          pair_count: 2,
          updated_count: 2,
          stale_count: 0,
          error_count: 0,
        },
      },
      [`POST ${API}/api/v1/portfolio/positions/600519/analysis`]: (request: { body: string }) => {
        analyzed = JSON.parse(request.body);
        return {
          status: 202,
          body: { task_id: "task-pos-1", status: "pending", message: "持仓分析已排队", analysis_phase: "auto" },
        };
      },
    }),
  });
  await app.press("label:真实持仓");
  await app.waitFor("华泰主账户");
  await app.press("label:分析持仓 600519");
  await app.waitFor("持仓分析任务 task-pos-1 · 持仓分析已排队");
  const analyzedBody = analyzed as Record<string, unknown> | null;
  expect(analyzedBody?.account_id).toBeUndefined();
  await app.press("label:刷新汇率");
  await app.waitFor("汇率截至 2026-12-30 · 币种对 2 · 更新 2 · 过期 0 · 失败 0");
  expect(app.texts().join(" ")).toContain("更新 2");
});

test("Round B: portfolio account edit", async () => {
  let updated: Record<string, unknown> | null = null;
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    network: portfolioRoutes({
      [`PUT ${API}/api/v1/portfolio/accounts/1`]: (request: { body: string }) => {
        updated = JSON.parse(request.body);
        return { body: { ...portfolioAccount, name: "新账户" } };
      },
    }),
  });
  await app.press("label:真实持仓");
  await app.waitFor("华泰主账户");
  await app.press("label:编辑账户 华泰主账户");
  await app.waitFor("编辑组合账户");
  await app.clear("label:编辑账户名称");
  await app.type("label:编辑账户名称", "新账户");
  await app.press("label:保存账户修改");
  await app.waitFor("账户已更新");
  const updatedBody = updated as Record<string, unknown> | null;
  expect(updatedBody?.name).toBe("新账户");
});

test("Round B: portfolio account delete", async () => {
  let deleted = 0;
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    network: portfolioRoutes({
      [`DELETE ${API}/api/v1/portfolio/accounts/1`]: () => {
        deleted += 1;
        return { body: { deleted: 1 } };
      },
    }),
  });
  await app.press("label:真实持仓");
  await app.waitFor("华泰主账户");
  await app.press("label:删除账户 华泰主账户");
  await app.waitFor("删除账户 华泰主账户？");
  await app.press("label:确认删除账户");
  await app.waitFor("账户已删除");
  expect(deleted).toBe(1);
});

test("Round B: screening status, hotspots, analyze top and promote watchlist", async () => {
  let analyzed: Record<string, unknown> | null = null;
  let promoted: Record<string, unknown> | null = null;
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    network: screeningRoutes({
      [`GET ${API}/api/v1/screening/status`]: {
        body: {
          enabled: true,
          available: true,
          engine: "screening-core",
          contract_version: "v1",
          version: "0.2.0",
          strategy_count: 2,
          supported_markets: ["cn", "us"],
          runs_persisted: 3,
        },
      },
      [`GET ${API}/api/v1/screening/hotspots?top=10`]: {
        body: {
          enabled: true,
          provider_used: "eastmoney",
          hotspot_count: 1,
          hotspots: [{ rank: 1, code: "300750", name: "宁德时代", score: 95 }],
          message: "",
        },
      },
      [`GET ${API}/api/v1/screening/history/run-1`]: { body: screeningRun },
      [`POST ${API}/api/v1/screening/runs/run-1/analyze-top`]: (request: { body: string }) => {
        analyzed = JSON.parse(request.body);
        return {
          body: {
            run_id: "run-1",
            top_n: 5,
            requested: 1,
            analyzed: [{ code: "600001", name: "示例银行", task_id: "task-top-1", status: "pending" }],
            message: "submitted",
          },
        };
      },
      [`POST ${API}/api/v1/screening/runs/run-1/promote-watchlist`]: (request: { body: string }) => {
        promoted = JSON.parse(request.body);
        return { body: { run_id: "run-1", top_n: 5, added_count: 1, skipped_count: 0, added: [{ code: "600001", name: "示例银行" }], watchlist_count: 2 } };
      },
    }),
  });
  await app.press("label:智能选股");
  await app.waitFor("双低选股");
  await app.press("text:历史记录");
  await app.waitFor("选股引擎状态与市场热点");
  await app.press("text:选股引擎状态与市场热点");
  await app.waitFor("screening-core");
  const text = app.texts().join(" ").replace(/\s+/g, " ");
  expect(text).toContain("screening-core");
  expect(text).toContain("持久化运行 3");
  expect(text).toContain("宁德时代");
  expect(text).toContain("来源 eastmoney");
  await app.waitFor("查看选股运行 run-1");
  await app.press("label:查看选股运行 run-1");
  await app.waitFor("后续动作");
  await app.press("label:分析前 N 名");
  await app.waitFor("已提交 1 个分析任务 · submitted");
  const analyzedBody = analyzed as Record<string, unknown> | null;
  expect(analyzedBody?.top_n).toBe(5);
  expect(analyzedBody?.report_type).toBe("detailed");
  await app.press("label:前 N 名加入自选");
  await app.waitFor("新增 1 个，跳过 0 个，自选总数 2");
  const promotedBody = promoted as Record<string, unknown> | null;
  expect(promotedBody?.top_n).toBe(5);
});

test("Round B: toggles auth protection off and on from settings overview", async () => {
  const bodies: Record<string, unknown>[] = [];
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    network: settingsBaseRoutes({
      [`GET ${API}/api/v1/auth/status`]: {
        body: {
          authEnabled: true,
          loggedIn: true,
          passwordSet: true,
          passwordChangeable: true,
          setupState: "enabled",
        },
      },
      [`GET ${API}/api/auth/status`]: {
        body: {
          authEnabled: true,
          loggedIn: true,
          passwordSet: true,
          passwordChangeable: true,
          setupState: "enabled",
        },
      },
      [`POST ${API}/api/v1/auth/settings`]: (request: { body: string }) => {
        const body = JSON.parse(request.body) as Record<string, unknown>;
        bodies.push(body);
        return {
          body: {
            authEnabled: body.authEnabled === true,
            loggedIn: true,
            passwordSet: true,
            passwordChangeable: true,
            setupState: body.authEnabled === true ? "enabled" : "disabled",
          },
        };
      },
    }),
  });
  await app.press("label:系统设置");
  await app.waitFor("登录保护设置");
  await app.type("label:登录保护当前密码", "old-secret");
  await app.press("label:关闭登录保护");
  await app.waitFor("关闭登录保护？");
  await app.press("label:确认关闭登录保护");
  await app.waitFor("登录保护已关闭");
  expect(bodies.length).toBe(1);
  expect(bodies[0]?.authEnabled).toBe(false);
  expect(bodies[0]?.currentPassword).toBe("old-secret");
});


test("Round E: custom strategy dialog builds YAML from structured fields", async () => {
  let posted: Record<string, unknown> | null = null;
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    network: agentRoutes({
      [`POST ${API}/api/v1/agent/strategies`]: (request: { body: string }) => {
        posted = JSON.parse(request.body);
        return { status: 201, body: { id: "structured", name: "结构化策略", source: "custom" } };
      },
    }),
  });
  await app.press("label:策略问股");
  await app.waitFor("分析策略");
  await app.press("label:新增自定义策略");
  await app.waitFor("新增自定义策略");
  await app.type("label:策略名称", "结构化策略");
  await app.type("label:策略说明", "识别趋势回踩机会");
  await app.press("label:保存自定义策略");
  await app.waitFor("自定义策略已创建");
  const yaml = String((posted as Record<string, unknown> | null)?.yaml ?? "");
  expect(yaml).toContain("结构化策略");
  expect(yaml).toContain("识别趋势回踩机会");
});

// ---------------------------------------------------------------------------
// Round C：web API base、登录守卫、决策信号创建
// ---------------------------------------------------------------------------

test("Round C: api base resolves same-origin from document.baseURI inside about:blank iframe", async () => {
  const scope = globalThis as {
    location?: unknown;
    document?: unknown;
    parent?: unknown;
  };
  const previous = { location: scope.location, document: scope.document, parent: scope.parent };
  try {
    scope.location = { protocol: "about:", href: "about:blank" };
    scope.document = { baseURI: "http://127.0.0.1:18080/alerts", referrer: "" };
    scope.parent = undefined;
    expect(apiBase()).toBe("");

    scope.document = { baseURI: "about:blank", referrer: "http://127.0.0.1:18080/" };
    expect(apiBase()).toBe("");

    scope.document = { baseURI: "about:blank", referrer: "" };
    scope.parent = { location: { href: "http://localhost:9000/home" } };
    expect(apiBase()).toBe("");

    scope.parent = undefined;
    expect(apiBase()).toBe("http://127.0.0.1:8000");
  } finally {
    scope.location = previous.location;
    scope.document = previous.document;
    scope.parent = previous.parent;
  }
});

test("Round C: redirects unauthenticated root to the login/setup page", async () => {
  const authStatus = {
    authEnabled: true,
    loggedIn: false,
    passwordSet: false,
    passwordChangeable: true,
    setupState: "enabled",
  };
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    network: homeRoutes({
      [`GET ${API}/api/v1/auth/status`]: { body: authStatus },
      [`GET ${API}/api/auth/status`]: { body: authStatus },
    }),
  });
  await app.waitFor("设置管理员密码");
  const text = app.texts().join(" ").replace(/\s+/g, " ");
  expect(text).not.toContain("快速分析");
  expect(text).not.toContain("重点自选");
  expect(text).not.toContain("无法加载首页概览");
  expect(text).not.toContain("今日概览");
  expect(text).not.toContain("系统设置");
});

test("Round C: redirects to password login when auth is enabled and unauthenticated", async () => {
  const authStatus = {
    authEnabled: true,
    loggedIn: false,
    passwordSet: true,
    passwordChangeable: true,
    setupState: "enabled",
  };
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    network: homeRoutes({
      [`GET ${API}/api/v1/auth/status`]: { body: authStatus },
      [`GET ${API}/api/auth/status`]: { body: authStatus },
    }),
  });
  await app.waitFor("输入管理员密码");
  const text = app.texts().join(" ").replace(/\s+/g, " ");
  expect(text).not.toContain("快速分析");
  expect(text).not.toContain("无法加载首页概览");
  expect(text).not.toContain("今日概览");
  expect(text).not.toContain("系统设置");
});

test("logs out through the API from the sidebar and returns to login", async () => {
  let loggedIn = true;
  let logoutCalls = 0;
  const status = () => ({
    authEnabled: true,
    loggedIn,
    passwordSet: true,
    passwordChangeable: true,
    setupState: "enabled",
  });
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    network: homeRoutes({
      [`GET ${API}/api/v1/auth/status`]: () => ({ body: status() }),
      [`GET ${API}/api/auth/status`]: () => ({ body: status() }),
      [`POST ${API}/api/v1/auth/logout`]: () => {
        logoutCalls += 1;
        loggedIn = false;
        return { body: { ok: true } };
      },
    }),
  });
  await app.waitFor("快速分析");
  await app.press("label:退出登录");
  await app.waitFor("退出登录？");
  await app.press("label:确认退出登录");
  await app.waitFor("输入管理员密码");
  expect(logoutCalls).toBe(1);
  const text = app.texts().join(" ");
  expect(text).toContain("输入管理员密码");
  expect(text).not.toContain("当前会话已通过登录验证");
});

test("Round C: creates a decision signal from the signals page form", async () => {
  let posted: Record<string, unknown> | null = null;
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    network: signalRoutes({
      [`POST ${API}/api/v1/decision-signals`]: (request: { body: string }) => {
        posted = JSON.parse(request.body);
        return {
          body: {
            item: { ...decisionSignal, id: 12, stock_code: "600000", stock_name: "浦发银行", action: "buy", action_label: "买入" },
            created: true,
          },
        };
      },
    }),
  });
  await app.press("label:决策信号");
  await app.waitFor("贵州茅台");
  await app.press("label:新建决策信号");
  await app.waitFor("新建决策信号对话框");
  await app.press("label:提交新建信号");
  await app.waitFor("请输入股票代码");
  await app.type("label:信号股票代码", "600000");
  await app.type("label:信号股票名称", "浦发银行");
  await app.press("label:信号操作");
  await app.press("买入");
  await app.press("label:信号来源类型");
  await app.press("手动");
  await app.clear("label:信号触发来源");
  await app.type("label:信号触发来源", "premarket_scan");
  await app.type("label:信号置信度", "0.8");
  await app.type("label:信号评分", "85");
  await app.type("label:信号理由", "量价突破");
  await app.press("label:提交新建信号");
  await app.waitFor("决策信号已创建");
  const body = posted as Record<string, unknown> | null;
  expect(body?.market).toBe("cn");
  expect(body?.stock_code).toBe("600000");
  expect(body?.stock_name).toBe("浦发银行");
  expect(body?.action).toBe("buy");
  expect(body?.source_type).toBe("manual");
  expect(body?.trigger_source).toBe("premarket_scan");
  expect(body?.confidence).toBe(0.8);
  expect(body?.score).toBe(85);
  expect(body?.reason).toBe("量价突破");
});

test("Round C: rejects out-of-range confidence in signal form without calling API", async () => {
  let calls = 0;
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    network: signalRoutes({
      [`POST ${API}/api/v1/decision-signals`]: () => {
        calls += 1;
        return { body: { item: decisionSignal, created: true } };
      },
    }),
  });
  await app.press("label:决策信号");
  await app.waitFor("贵州茅台");
  await app.press("label:新建决策信号");
  await app.waitFor("新建决策信号对话框");
  await app.type("label:信号股票代码", "600000");
  await app.type("label:信号置信度", "1.5");
  await app.press("label:提交新建信号");
  await app.waitFor("置信度必须在 0 到 1 之间");
  expect(calls).toBe(0);
});

test("Round C: agent send failure shows the real llm-not-configured message", async () => {
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    network: agentRoutes({
      [`POST ${API}/api/v1/agent/chat/stream`]: {
        status: 503,
        body: {
          error: "service_unavailable",
          message: "未配置可用的 LLM provider（请设置 OPENAI_API_KEY、OPENAI_BASE_URL）",
        },
      },
    }),
  });
  await app.press("label:策略问股");
  await app.waitFor("分析策略");
  await app.type("label:策略问股输入", "分析 600519");
  await app.press("label:发送问题");
  await app.waitFor("尚未配置 LLM Provider");
  const text = app.texts().join(" ").replace(/\s+/g, " ");
  expect(text).not.toContain("策略问股不可用 · 暂不可用");
  expect(text).toContain("未配置可用的 LLM provider");
});

// ---------------------------------------------------------------------------
// UI 深修 C：设置/登录/用量/文案
// ---------------------------------------------------------------------------

test("overview shows a single login-protection state without capability badges", async () => {
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    network: settingsBaseRoutes(),
  });
  await app.press("label:系统设置");
  await app.waitFor("服务状态");
  const text = app.texts().join(" ").replace(/\s+/g, " ");
  expect(text).toContain("正常");
  expect(text).toContain("未开启");
  expect(text).toContain("登录保护");
  expect(text).not.toContain("登录保护未开启");
  expect(text).not.toContain("已登录");
  expect(text).not.toContain("支持改密");
  expect(text).not.toContain("认证未开启");
  expect(text).not.toContain("/api/health");
});

test("login setup validates password length and reports mismatch on the confirm field", async () => {
  let called = 0;
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    network: homeRoutes({
      [`GET ${API}/api/v1/auth/status`]: {
        body: {
          authEnabled: true,
          loggedIn: false,
          passwordSet: false,
          passwordChangeable: true,
          setupState: "enabled",
        },
      },
      [`GET ${API}/api/auth/status`]: {
        body: {
          authEnabled: true,
          loggedIn: false,
          passwordSet: false,
          passwordChangeable: true,
          setupState: "enabled",
        },
      },
      [`POST ${API}/api/v1/auth/settings`]: () => {
        called += 1;
        return { body: { authEnabled: true, loggedIn: false, passwordSet: true, passwordChangeable: true, setupState: "enabled" } };
      },
    }),
  });
  await app.waitFor("设置管理员密码");
  await app.type("label:管理员密码", "abc");
  await app.type("label:确认密码", "abcdef");
  await app.press("label:设置管理员密码");
  await app.waitFor("密码长度不足，至少需要 6 位");
  expect(called).toBe(0);
  await app.clear("label:管理员密码");
  await app.type("label:管理员密码", "abcdef");
  await app.type("label:确认密码", "abcdeg");
  await app.press("label:设置管理员密码");
  await app.waitFor("两次输入的密码不一致");
  expect(called).toBe(0);
});

test("narrow settings switch sections through a dropdown instead of clipped tabs", async () => {
  const app = await open("./App.tsx", {
    width: 960,
    height: 720,
    network: settingsBaseRoutes(),
  });
  await app.press("label:打开导航");
  await app.press("label:系统设置");
  await app.waitFor("服务状态");
  await app.press("label:设置分组");
  await app.press("关于");
  await app.waitFor("开源许可");
  expect(app.texts().join(" ")).toContain("Daily Stock Analysis");
  const versionHits = (app.texts().join(" ").match(/版本 0\.1\.0/g) || []).length;
  expect(versionHits).toBe(1);
});

test("notifications guide configuration when no channel is configured", async () => {
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    network: settingsBaseRoutes({
      [`GET ${API}/api/v1/notify/channels`]: {
        body: {
          channels: [{ id: "email", display_name: "Email", configured: false }],
        },
      },
    }),
  });
  await app.press("label:系统设置");
  await app.press("role:tab[通知渠道]");
  await app.waitFor("尚未配置任何通知渠道");
  const text = app.texts().join(" ").replace(/\s+/g, " ");
  expect(text).toContain("邮件");
  expect(text).toContain("请在服务端配置渠道凭据（如邮件 HTTP bridge、机器人 Webhook），重启后刷新再测试。");
  expect(text).not.toContain("需在服务端配置该渠道凭据后可用。");
});

// ---------------------------------------------------------------------------
// 客户端自动更新：关于页状态机、启动检查
// ---------------------------------------------------------------------------

const APP_UPDATE = {
  version: "0.2.0",
  notes: "- 新增自动更新\n- 修复若干问题",
  url: "https://example.com/releases/v0.2.0",
  canInstall: true,
  shell: false,
};

function updaterModules(overrides: Record<string, unknown> = {}) {
  return {
    "nsh/updater": {
      checkForUpdate: () => null,
      shellInfo: () => ({ version: "0.1.0", build: 1, nshVersion: "0.11.1", packages: false }),
      downloadUpdate: () => {},
      installAndRestart: () => {},
      installOnQuit: () => {},
      ...overrides,
    },
  };
}

test("Round U: About panel checks for updates and reports up to date", async () => {
  let checks = 0;
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    network: homeRoutes(),
    modules: updaterModules({
      checkForUpdate: () => {
        checks += 1;
        return null;
      },
    }),
  });
  await app.waitFor("快速分析");
  await app.press("label:系统设置");
  await app.waitFor("插件中心");
  await app.press("role:tab[关于]");
  await app.waitFor("软件更新");
  await app.waitFor("优先使用差分更新，更快更省流量；差分不可用时自动回退完整安装包。下载和安装过程不会打断当前操作。");
  await app.press("label:检查更新");
  await app.waitFor("当前已是最新版本");
  expect(checks).toBeGreaterThanOrEqual(2);
});

test("Round U: startup check shows update badge, downloads and restarts", async () => {
  let downloadCalls = 0;
  let installRestarts = 0;
  let quitCalls = 0;
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    network: homeRoutes(),
    modules: updaterModules({
      checkForUpdate: () => APP_UPDATE,
      downloadUpdate: () => {
        downloadCalls += 1;
        return Promise.resolve();
      },
      installAndRestart: () => {
        installRestarts += 1;
      },
      installOnQuit: () => {
        quitCalls += 1;
      },
    }),
  });
  await app.waitFor("发现新版本 v0.2.0");
  await app.press("label:发现新版本 v0.2.0");
  await app.waitFor("更新说明");
  await app.press("label:下载并更新（重启）");
  await app.waitFor("更新已安装，应用正在重启。");
  expect(downloadCalls).toBe(1);
  expect(installRestarts).toBe(1);
  expect(quitCalls).toBe(0);
});

test("Round T: title bar insets reserve window controls without changing web layout", () => {
  expect(titleBarPadding({ left: 0, right: 0 })).toEqual({});
  expect(titleBarPadding(null)).toEqual({});
  expect(titleBarPadding({ left: 0, right: 140 })).toEqual({ paddingRight: 148 });
  expect(titleBarPadding({ left: 78, right: 0 })).toEqual({ paddingLeft: 86 });
  expect(titleBarPadding({ left: 78, right: 140 })).toEqual({ paddingLeft: 86, paddingRight: 148 });
  expect(titleBarPadding({ left: 2, right: 4 })).toEqual({ paddingLeft: 16, paddingRight: 16 });
});

test("Round U: progress helpers format downloaded bytes and percent", () => {
  expect(updateProgressPercent({ received: 37, total: 100 })).toBe(37);
  expect(formatUpdateProgress({ received: 37, total: 100 })).toBe("37%（37 B / 100 B）");
  expect(updateProgressPercent({ received: 2048, total: null })).toBeNull();
  expect(formatUpdateProgress({ received: 2048, total: null })).toBe("已下载 2.0 KB");
  expect(formatUpdateProgress(null)).toBe("准备下载…");
});

test("Round U: schedule install on quit calls installOnQuit", async () => {
  let downloadCalls = 0;
  let quitCalls = 0;
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    network: homeRoutes(),
    modules: updaterModules({
      checkForUpdate: () => ({ ...APP_UPDATE, version: "0.2.1" }),
      downloadUpdate: () => {
        downloadCalls += 1;
        return Promise.resolve();
      },
      installOnQuit: () => {
        quitCalls += 1;
      },
    }),
  });
  await app.waitFor("快速分析");
  await app.press("label:发现新版本 v0.2.1");
  await app.waitFor("退出时安装");
  await app.press("label:退出时安装");
  await app.waitFor("已安排在退出时安装，下次启动自动使用新版本。");
  expect(downloadCalls).toBe(1);
  expect(quitCalls).toBe(1);
});

test("Round U: manual update link opens when the platform cannot install", async () => {
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    network: homeRoutes(),
    modules: updaterModules({
      checkForUpdate: () => ({ ...APP_UPDATE, version: "0.3.0", canInstall: false }),
    }),
  });
  await app.waitFor("快速分析");
  await app.press("label:系统设置");
  await app.waitFor("插件中心");
  await app.press("role:tab[关于]");
  await app.waitFor("软件更新");
  await app.waitFor("发现新版本 v0.3.0");
  await app.press("label:前往下载");
  await app.waitFor("当前平台不支持应用内自动安装，请前往发布页面下载对应安装包。");
  expect(app.openedUrls()).toContain(APP_UPDATE.url);
});

test("Round U: update check error is Chinese and retries successfully", async () => {
  let failCheck = true;
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    network: homeRoutes(),
    modules: updaterModules({
      checkForUpdate: () => {
        if (failCheck) throw new Error("network timeout");
        return null;
      },
    }),
  });
  await app.waitFor("快速分析");
  await app.press("label:系统设置");
  await app.waitFor("插件中心");
  await app.press("role:tab[关于]");
  await app.waitFor("软件更新");
  await app.press("label:检查更新");
  await app.waitFor("网络连接失败，请检查网络后重试");
  failCheck = false;
  await app.press("label:重试更新操作");
  await app.waitFor("当前已是最新版本");
});


// ---------------------------------------------------------------------------
// Round V：服务端连接设置与离线引导
// ---------------------------------------------------------------------------

test("Round V: server base normalization and validation", () => {
  expect(normalizeServerBase("  http://127.0.0.1:8000/// ")).toBe("http://127.0.0.1:8000");
  expect(normalizeServerBase("https://api.example.com/dsa/")).toBe("https://api.example.com/dsa");
  expect(normalizeServerBase("   ")).toBe("");

  expect(validateServerBase("http://127.0.0.1:8000/")).toEqual({
    ok: true,
    value: "http://127.0.0.1:8000",
  });
  expect(validateServerBase("https://stock.example.com")).toEqual({
    ok: true,
    value: "https://stock.example.com",
  });
  expect(validateServerBase("")).toEqual({ ok: true, value: "" });

  const badScheme = validateServerBase("ftp://127.0.0.1:8000");
  expect(badScheme.ok).toBe(false);
  const missingScheme = validateServerBase("127.0.0.1:8000");
  expect(missingScheme.ok).toBe(false);
  const jsUrl = validateServerBase("javascript:alert(1)");
  expect(jsUrl.ok).toBe(false);
});

test("Round V: server override takes priority, normalizes and clears back to default", () => {
  try {
    setServerOverride("  http://192.168.1.10:8000/  ");
    expect(apiBase()).toBe("http://192.168.1.10:8000");
    expect(errorMessage(new TypeError("Failed to fetch"))).toBe(
      "无法连接到服务端 http://192.168.1.10:8000",
    );
    expect(errorMessage(new Error("Network request failed: GET /api/health"))).toBe(
      "无法连接到服务端 http://192.168.1.10:8000",
    );

    setServerOverride("");
    expect(apiBase()).toBe("");

    clearServerOverride();
    expect(apiBase()).toBe("http://127.0.0.1:8000");
  } finally {
    clearServerOverride();
  }
});

test("Round V: settings tests a remote server, saves it and restores default", async () => {
  const remote = "http://192.168.1.10:8000";
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    network: homeRoutes({
      [`GET ${remote}/api/health`]: {
        body: { status: "ok", timestamp: "2026-12-30T10:00:00Z", version: "0.2.0", uptime_seconds: 3661 },
      },
    }),
  });
  await app.press("label:系统设置");
  await app.press("role:tab[服务器连接]");
  await app.waitFor("当前生效地址");
  await app.waitFor("来源：默认");

  await app.clear("label:服务端地址");
  await app.type("label:服务端地址", `${remote}/`);
  await app.press("label:测试连接");
  await app.waitFor("连接正常 · 版本 0.2.0 · 运行时长 1 时 1 分 1 秒（不代表数据库、模型或通知已就绪）");

  await app.press("label:保存服务器地址");
  await app.waitFor("来源：自定义");
  await app.waitUntil(() => app.storage()[SERVER_BASE_KEY] === remote);
  expect(app.texts().join(" ")).toContain(remote);

  await app.press("label:恢复默认服务器地址");
  await app.waitFor("来源：默认");
  await app.waitUntil(() => !(SERVER_BASE_KEY in app.storage()));
});

test("Round V: settings test connection failure shows Chinese reason", async () => {
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    network: homeRoutes(),
  });
  await app.press("label:系统设置");
  await app.press("role:tab[服务器连接]");
  await app.waitFor("测试连接");
  await app.clear("label:服务端地址");
  await app.type("label:服务端地址", "http://192.168.1.20:8000");
  await app.press("label:测试连接");
  await app.waitFor("无法连接到服务端 http://192.168.1.20:8000，请确认服务端已启动且地址正确");
});

test("Round V: invalid server address shows inline error and is not saved", async () => {
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    network: homeRoutes(),
  });
  await app.press("label:系统设置");
  await app.press("role:tab[服务器连接]");
  await app.waitFor("测试连接");
  await app.clear("label:服务端地址");
  await app.type("label:服务端地址", "ftp://127.0.0.1:8000");
  await app.press("label:保存服务器地址");
  await app.waitFor("服务端地址必须以 http:// 或 https:// 开头");
  expect(SERVER_BASE_KEY in app.storage()).toBe(false);
});

test("Round V: offline prompt appears and jumps to server settings", async () => {
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    network: homeRoutes({
      [`GET ${API}/api/health`]: { error: "connect ECONNREFUSED 127.0.0.1:8000" },
    }),
  });
  await app.waitFor("无法连接到服务端 http://127.0.0.1:8000");
  await app.waitFor("未连接");
  expect(app.texts()).toContain("服务版本 未连接");
  await app.press("label:配置服务器地址");
  await app.waitFor("当前生效地址");
  await app.waitFor("来源：默认");
  await app.waitFor("测试连接");
});

test("Round 4: offline home summary shows placeholders instead of zero counts", async () => {
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    network: homeRoutes({
      [`GET ${API}/api/v1/history?limit=5`]: { error: "connect ECONNREFUSED 127.0.0.1:8000" },
      [`GET ${API}/api/v1/stocks/watchlist`]: { error: "connect ECONNREFUSED 127.0.0.1:8000" },
      [`GET ${API}/api/v1/alerts/rules?page_size=100`]: { error: "connect ECONNREFUSED 127.0.0.1:8000" },
      [`GET ${API}/api/health`]: { error: "connect ECONNREFUSED 127.0.0.1:8000" },
    }),
  });
  await app.waitFor("无法加载首页概览");
  const text = app.texts().join(" ").replace(/\s+/g, " ");
  expect(text).toContain("启用中的提醒规则： —");
  expect(text).toContain("自选股票： —");
  expect(text).toContain("分析历史： —");
  expect(text).not.toContain("0 条启用提醒");
  expect(text).not.toContain("0 只自选");
  expect(text).not.toContain("共 0 只");
  expect(text).not.toContain("共 0 条");
});

test("Round V: saved server address restores before first request", async () => {
  const remote = "http://192.168.1.30:8000";
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    storage: { [SERVER_BASE_KEY]: remote },
    network: {
      [`GET ${remote}/api/health`]: {
        body: { status: "ok", timestamp: "2026-12-30T10:00:00Z", version: "0.2.0", uptimeSeconds: 10 },
      },
      [`GET ${remote}/api/v1/auth/status`]: { body: { loggedIn: false, auth_enabled: false } },
    },
  });
  await app.press("label:系统设置");
  await app.press("role:tab[服务器连接]");
  await app.waitFor("来源：自定义");
  expect(app.texts()).toContain(remote);
});


test("Round W: embedded server starts on desktop, exposes URL and prioritizes custom override", async () => {
  const embedded = "http://127.0.0.1:54321";
  const custom = "http://10.0.0.8:9000";
  try {
    resetEmbeddedServerState();
    clearServerOverride();
    let release: ((value: string) => void) | null = null;
    setEmbeddedServerAdapter({
      start: () =>
        new Promise<string>((resolve) => {
          release = resolve;
        }),
      runningUrl: () => "",
      stop: () => {},
    });
    const pending = startEmbeddedServer({ os: "macos" });
    expect(embeddedServerStatus()).toBe("starting");
    expect(embeddedServerSupported("web")).toBe(false);
    expect(embeddedServerSupported("macos")).toBe(true);
    release!(`${embedded}/`);
    await pending;
    expect(embeddedServerStatus()).toBe("running");
    expect(embeddedServerUrl()).toBe(embedded);
    expect(apiBase()).toBe(embedded);
    expect(errorMessage(new TypeError("Failed to fetch"))).toBe(`无法连接到服务端 ${embedded}`);

    setServerOverride(`${custom}/`);
    expect(apiBase()).toBe(custom);
    expect(errorMessage(new TypeError("Failed to fetch"))).toBe(`无法连接到服务端 ${custom}`);

    clearServerOverride();
    expect(apiBase()).toBe(embedded);
  } finally {
    resetEmbeddedServerState();
    clearServerOverride();
  }
});

test("Round W: embedded server failure records Chinese reason and retry recovers", async () => {
  const embedded = "http://127.0.0.1:54322";
  try {
    resetEmbeddedServerState();
    clearServerOverride();
    let fail = true;
    setEmbeddedServerAdapter({
      start: async () => {
        if (fail) throw new Error("端口已被占用，无法启动内嵌服务端");
        return embedded;
      },
      runningUrl: () => "",
      stop: () => {},
    });
    await startEmbeddedServer({ os: "linux" }).catch(() => {});
    expect(embeddedServerStatus()).toBe("failed");
    expect(embeddedServerError()).toBe("端口已被占用，无法启动内嵌服务端");
    expect(apiBase()).toBe("http://127.0.0.1:8000");

    fail = false;
    const url = await retryEmbeddedServer({ os: "linux" });
    expect(url).toBe(embedded);
    expect(embeddedServerStatus()).toBe("running");
    expect(embeddedServerError()).toBe("");
    expect(apiBase()).toBe(embedded);
  } finally {
    resetEmbeddedServerState();
    clearServerOverride();
  }
});

test("Round W: web platform never calls embedded start", async () => {
  try {
    resetEmbeddedServerState();
    clearServerOverride();
    let calls = 0;
    setEmbeddedServerAdapter({
      start: async () => {
        calls += 1;
        return "http://127.0.0.1:54323";
      },
      runningUrl: () => "",
      stop: () => {},
    });
    const url = await startEmbeddedServer({ os: "web" });
    expect(url).toBe("");
    expect(calls).toBe(0);
    expect(embeddedServerStatus()).toBe("disabled");
    expect(embeddedServerUrl()).toBe("");
  } finally {
    resetEmbeddedServerState();
    clearServerOverride();
  }
});

test("Round W: web platform skips embedded server and keeps same-origin/custom modes", async () => {
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    platform: "web",
    network: homeRoutes(),
  });
  await app.waitFor("股票智能分析");
  expect(app.texts().join(" ")).not.toContain("内嵌服务端启动失败");
  await app.press("label:系统设置");
  await app.press("role:tab[服务器连接]");
  await app.waitFor("当前生效地址");
  await app.waitFor("Web 版使用当前站点同源服务端或下方自定义地址，不支持内嵌服务端。");
  expect(app.texts().join(" ")).not.toContain("本机内嵌服务端（桌面默认）");
});


test("Round 2: data center rejects invalid stock code without exposing service_unavailable", async () => {
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    network: dataRoutes(),
  });
  await app.press("label:数据中心");
  await app.waitFor("贵州茅台");
  await app.clear("label:数据中心股票代码");
  await app.type("label:数据中心股票代码", "BADCODE");
  await app.press("text:查询行情");
  await app.waitFor("无法识别股票代码 BADCODE，请检查输入（示例：600519、HK00700、AAPL）");
  const text = app.texts().join(" ");
  expect(text).not.toContain("service_unavailable");
  expect(text).toContain("贵州茅台");
  expect(text).toContain("1,728.00");
});

test("Round 2: offline banner opens server connection section from inside settings", async () => {
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    network: homeRoutes({
      [`GET ${API}/api/health`]: { error: "connect ECONNREFUSED 127.0.0.1:8000" },
    }),
  });
  await app.press("label:系统设置");
  await app.waitFor("服务状态");
  await app.press("label:配置服务器地址");
  await app.waitFor("当前生效地址");
  await app.waitFor("测试连接");
});

test("Round 2: plugin center uses unified terminology and Chinese core plugin names", async () => {
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    network: settingsBaseRoutes({
      [`GET ${API}/api/v1/plugins`]: {
        body: {
          statuses: [
            {
              id: "llm-core",
              name: "LLM Core",
              version: "0.1.0",
              state: "running",
              enabled: true,
              capabilities: [],
              requires: [],
              provides: ["llm.service"],
            },
          ],
          startup_order: ["llm-core"],
        },
      },
    }),
  });
  await app.press("label:系统设置");
  await app.press("role:tab[插件中心]");
  await app.waitFor("插件由系统统一管理");
  const text = app.texts().join(" ").replace(/\s+/g, " ");
  expect(text).toContain("LLM 服务");
  expect(text).not.toContain("LLM Core");
  expect(text).not.toContain("暂无可用模块");
});

test("Round 2: settings page shows single section description and overlined alert row", async () => {
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    network: settingsBaseRoutes(),
  });
  await app.press("label:系统设置");
  await app.press("role:tab[外观]");
  await app.waitFor("当前：跟随系统。跟随系统时，界面会随操作系统的浅色/深色自动切换。");
  const text = app.texts().join(" ");
  expect(text).not.toContain("跟随系统会响应操作系统的浅色/深色切换");
  expect(text).not.toContain("外观选择跟随系统时会响应");
});

test("Round 3: settings LLM card renders provider and model display names", async () => {
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    network: settingsBaseRoutes({
      [`GET ${API}/api/v1/agent/status`]: {
        body: {
          backend: "agent-core",
          available: true,
          experimental: false,
          version: "0.1.0",
          error_code: null,
          message: "openai / gpt-4o-mini",
        },
      },
      [`GET ${API}/api/v1/agent/models`]: {
        body: {
          models: [
            {
              deployment_id: "openai:gpt-4o-mini",
              model: "gpt-4o-mini",
              provider: "openai",
              source: "openai",
              api_base: "https://api.openai.com/v1",
              is_primary: true,
              is_fallback: false,
            },
          ],
        },
      },
    }),
  });
  await app.press("label:系统设置");
  await app.press("role:tab[LLM 与数据源]");
  await app.waitFor("OpenAI · GPT-4o mini");
  const text = app.texts().join(" ").replace(/\s+/g, " ");
  expect(text).toContain("GPT-4o mini");
  expect(text).not.toContain("openai / gpt-4o-mini");
  expect(text).not.toContain("openai:gpt-4o-mini");
});

test("Round 3: holdings shows uncached prices as loading placeholder, missing price and retries risk", async () => {
  let snapshotCalls = 0;
  let riskCalls = 0;
  const missingPosition = {
    ...portfolioPosition,
    symbol: "600036",
    quantity: 100,
    avg_cost: 40,
    total_cost: 4000,
    last_price: 0,
    market_value_base: 0,
    unrealized_pnl_base: 0,
    unrealized_pnl_pct: null,
    price_source: "missing",
    price_date: null,
    price_stale: true,
    price_available: false,
  };
  const partialSnapshot = {
    ...portfolioSnapshot,
    total_market_value: 172800,
    total_equity: 192800,
    unrealized_pnl: 12800,
    accounts: [
      {
        ...portfolioSnapshot.accounts[0],
        total_market_value: 172800,
        total_equity: 192800,
        unrealized_pnl: 12800,
        positions: [portfolioPosition, missingPosition],
      },
    ],
  };
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    network: portfolioRoutes({
      [`GET ${API}/api/v1/portfolio/snapshot?cost_method=fifo`]: () => {
        snapshotCalls += 1;
        return { body: partialSnapshot, delay: snapshotCalls > 1 ? 900 : 0 };
      },
      [`GET ${API}/api/v1/portfolio/risk?cost_method=fifo`]: () => {
        riskCalls += 1;
        if (riskCalls === 1) {
          return { status: 500, body: { error: "internal_error", message: "risk failed" } };
        }
        return { body: portfolioRisk };
      },
    }),
  });
  await app.press("label:真实持仓");
  await app.waitFor("600036");
  await app.waitFor("1 只持仓缺价，总权益暂不完整");
  let text = app.texts().join(" ").replace(/\s+/g, " ");
  expect(text).toContain("总权益");
  expect(text).toContain("—");
  expect(text).toContain("无价格");
  expect(text).toContain("无法加载风险报告");
  await app.press("重试");
  await app.waitFor("风险报告");
  await app.press("label:刷新持仓");
  await app.waitFor("加载中");
  text = app.texts().join(" ").replace(/\s+/g, " ");
  expect(text).toContain("估值加载中，请稍候");
  await app.waitFor("无价格");
});

function routesForBase(base: string, overrides: Record<string, StubResponse> = {}) {
  const shifted: Record<string, StubResponse> = {};
  for (const [key, value] of Object.entries(homeRoutes())) {
    shifted[key.replaceAll(API, base)] = value as StubResponse;
  }
  return { ...shifted, ...overrides };
}

function embeddedModules(
  start: (...args: unknown[]) => unknown,
  runningUrl: () => string = () => "",
) {
  return {
    "dsa-native": {
      "EmbeddedServer.start": start,
      "EmbeddedServer.runningUrl": runningUrl,
      "EmbeddedServer.stop": () => {},
    },
  };
}

test("Round W: desktop app uses embedded URL for first request and settings shows running", async () => {
  const embedded = "http://127.0.0.1:54324";
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    platform: "macos",
    network: routesForBase(embedded),
    modules: embeddedModules(() => embedded, () => embedded),
  });
  await app.waitFor("今日概览");
  await app.waitFor("连接正常");
  expect(app.texts().join(" ")).not.toContain("无法连接到服务端");
  await app.press("label:系统设置");
  await app.press("role:tab[服务器连接]");
  await app.waitFor("当前生效地址");
  await app.waitFor("来源：内嵌服务端");
  await app.waitFor(`运行中 ${embedded}`);
  await app.press("label:测试连接");
  await app.waitFor("连接正常 · 版本 0.1.0 · 运行时长 1 时 0 分 0 秒（不代表数据库、模型或通知已就绪）");
});

test("Round W: embedded startup failure shows reason, retry button and settings error", async () => {
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    platform: "macos",
    network: homeRoutes(),
    modules: embeddedModules(() => {
      throw new Error("内嵌服务端可执行文件缺失");
    }),
  });
  await app.waitFor("内嵌服务端启动失败：内嵌服务端可执行文件缺失");
  expect(app.texts()).toContain("服务版本 未连接");
  await app.press("label:配置服务器地址");
  await app.waitFor("当前生效地址");
  await app.waitFor("启动失败：内嵌服务端可执行文件缺失");
  await app.waitFor("重试内嵌服务端");
  await app.waitFor("切回本机内嵌");
});

test("Round W: custom saved address wins over running embedded server and can switch back", async () => {
  const embedded = "http://127.0.0.1:54325";
  const custom = "http://192.168.1.50:8000";
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    platform: "macos",
    storage: { [SERVER_BASE_KEY]: custom },
    network: { ...routesForBase(custom), ...routesForBase(embedded) },
    modules: embeddedModules(() => embedded, () => embedded),
  });
  await app.waitFor("今日概览");
  await app.press("label:系统设置");
  await app.press("role:tab[服务器连接]");
  await app.waitFor("当前生效地址");
  await app.waitFor("来源：自定义");
  await app.waitFor(`运行中 ${embedded}`);
  await app.waitFor("当前使用");
  await app.press("label:切回本机内嵌");
  await app.waitFor("来源：内嵌服务端");
  await app.waitUntil(() => !(SERVER_BASE_KEY in app.storage()));
  expect(app.texts()).toContain(embedded);
});
