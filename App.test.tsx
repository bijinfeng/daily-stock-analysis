import { expect, open, test } from "nsh/test";

const API = "http://127.0.0.1:8000";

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
  await app.waitFor("今日决策信号");
  await app.press("role:tab[分析任务]");
  await app.waitFor("最近分析记录来自后端分析历史；运行选股和回测可前往对应模块。");
  await app.press("role:tab[概览]");
  await app.waitFor("重点自选");
});

test("opens the navigation sheet in a narrow window", async () => {
  const app = await open("./App.tsx", { width: 960, height: 720 });
  await app.press("label:打开导航");
  await app.waitFor("插件中心");
  await app.press("label:真实持仓");
  await app.waitFor("账户、交易流水、FIFO 成本、风险与券商 CSV 导入。");
  expect(app.texts()).toContain("真实持仓");
});

test("reads the native contract version from Rust", async () => {
  const app = await open("./App.tsx", { width: 1440, height: 900 });
  expect(app.texts()).toContain("Rust Core 0.1.0 · phase-2");
});

test("loads quote and history in the data center", async () => {
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    network: dataRoutes(),
  });
  await app.press("label:数据中心");
  await app.waitFor("贵州茅台");
  expect(app.texts()).toContain("1728.00");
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
  expect(app.texts()).toContain("1728.00");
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
  expect(app.texts()).toContain("1728.00");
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
  expect(app.texts()).toContain("1728.00");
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
  expect(app.texts()).toContain("1728.00");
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
  expect(text).toContain("价格穿越 · 600519 · 下穿 1600.00");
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
  await app.waitFor("提醒中心不可用 · 该功能插件已禁用");
  expect(app.texts()).toContain("服务端返回 503，当前功能插件未启用。启用后重新加载即可恢复。");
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
  await app.waitFor("决策信号不可用 · 该功能插件已禁用");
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
  expect(text).toContain("pe_ttm_max");
  expect(text).toContain("pb_max");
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
  await app.waitFor("智能选股不可用 · 该功能插件已禁用");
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
  await app.waitFor("run-1 · 2026-12-28 15:00:00");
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
  await app.waitFor("A 股双低稳健");
  expect(app.texts().join(" ")).toContain("双低选股");
  await app.press("label:载入视图 A 股双低稳健");
  await app.waitFor("已载入视图：A 股双低稳健");
  await app.press("label:删除视图 A 股双低稳健");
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
  expect(text).toContain("19.28 万");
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
  await app.waitFor("组合不可用 · 该功能插件已禁用");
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
      quantity: 58,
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
    { key: "成交价", value: "次日开盘价加减滑点" },
    { key: "手续费", value: "按成交金额收取双边佣金" },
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
  expect(text).toContain("基准：买入持有");
  expect(text).toContain("次日开盘价加减滑点");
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
  await app.waitFor("回测不可用 · 该功能插件已禁用");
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
  expect(text).toContain("66.7%");
  expect(text).toContain("共 1 条后验记录");
  await app.press("label:展开后验明细 101");
  await app.waitFor("方向判断");
  const detail = app.texts().join(" ").replace(/\s+/g, " ");
  expect(detail).toContain("窗口结束");
  expect(detail).toContain("方向正确");
  expect(detail).toContain("1605.00");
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
      dataModel: { title: "回测结果卡片", summary: "年化收益 12.5%" },
      components: [
        { id: "root", component: "Column", children: ["t_title", "t_summary"] },
        { id: "t_title", component: "Text", text: { "@path": "/title" }, variant: "body" },
        { id: "t_summary", component: "Text", text: { "@path": "/summary" }, variant: "caption" },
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
  await app.waitFor("策略问股不可用 · 该功能插件已禁用");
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
  await app.waitFor("策略问股不可用 · 该功能插件已禁用");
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
  await app.waitFor("策略 YAML");
  await app.type("label:策略名称", "新自定义策略");
  await app.type("label:策略 YAML", "name: new_custom_strategy");
  await app.press("label:保存自定义策略");
  await app.waitFor("自定义策略已创建");
  expect((posted as Record<string, unknown> | null)?.name).toBe("新自定义策略");
  expect((posted as Record<string, unknown> | null)?.yaml).toContain("new_custom_strategy");
  await app.press("label:删除策略 我的均线策略");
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
// 组件画廊（设计系统验收页）
// ---------------------------------------------------------------------------

test("renders the component gallery tabs and semantic tokens", async () => {
  const app = await open("./App.tsx", { width: 1440, height: 900 });
  await app.press("label:组件画廊");
  await app.waitFor("语义 token");
  const text = app.texts().join(" ").replace(/\s+/g, " ");
  expect(text).toContain("红涨绿跌 + 符号");
  expect(text).toContain("primary");
  expect(text).toContain("主要操作");
  await app.press("role:tab[表单]");
  await app.waitFor("输入控件");
  await app.press("role:tab[数据与反馈]");
  await app.waitFor("提示条");
  await app.press("role:tab[弹层]");
  await app.waitFor("浮层与菜单");
});

test("operates gallery dialog and sheet with keyboard-reachable controls", async () => {
  const app = await open("./App.tsx", { width: 1440, height: 900 });
  await app.press("label:组件画廊");
  await app.waitFor("语义 token");
  await app.press("role:tab[弹层]");
  await app.waitFor("打开对话框");
  await app.press("label:打开左侧面板");
  await app.waitFor("面板内容");
  await app.press("关闭面板");
  await app.waitFor("打开左侧面板");
  await app.press("label:打开对话框");
  await app.waitFor("对话框示例");
  await app.type("label:对话框备注", "验收备注");
  await app.press("label:确认对话框");
  await app.waitFor("对话框已确认");
});

test("triggers gallery menu and toast feedback", async () => {
  const app = await open("./App.tsx", { width: 1440, height: 900 });
  await app.press("label:组件画廊");
  await app.waitFor("语义 token");
  await app.press("role:tab[弹层]");
  await app.waitFor("打开操作菜单");
  await app.press("label:打开操作菜单");
  await app.waitFor("组合操作");
  await app.press("刷新估值");
  await app.waitFor("已选择：刷新估值");
  await app.press("label:触发轻提示");
  await app.waitFor("示例提示已送达");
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
      called_at: "2026-12-30T10:15:00",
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
  expect(text).toContain("1 个模型");
  expect(text).toContain("analysis");
  expect(text).toContain("480 Tokens");
  expect(text).toContain("420 ms");
  expect(text).toContain("2026-12-30 10:15:00");
  expect(text).toContain("600519");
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
  await app.waitFor("Token 用量不可用 · 该功能插件已禁用");
  expect(app.texts().join(" ")).toContain("请确认 usage-core 插件已启用后重试");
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
  expect(listText).toContain("email");
  await app.press("label:发送测试 wecom");
  await app.waitFor("wecom · 测试通知已投递");
  expect(app.texts().join(" ")).toContain("wecom · 已投递");
  const body = posted as Record<string, unknown> | null;
  expect(body?.channel).toBe("wecom");
  expect(typeof body?.title).toBe("string");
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
  await app.waitFor("通知渠道不可用 · 该功能插件已禁用");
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
  await app.waitFor("gpt-4o-mini");
  const text = app.texts().join(" ").replace(/\s+/g, " ");
  expect(text).toContain("llm-core");
  expect(text).toContain("可用");
  expect(text).toContain("1 provider(s) ready");
  expect(text).toContain("主模型");
  expect(text).toContain("openai:gpt-4o-mini");
  expect(text).toContain("腾讯行情");
  expect(text).toContain("运行中");
  expect(text).toContain("quote");
  expect(text).not.toContain("LLM Core");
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
  expect(validate?.path).toBe("legacy");

  await app.press("label:确认导入旧数据");
  await app.waitFor("旧数据导入完成");
  text = app.texts().join(" ").replace(/\s+/g, " ");
  expect(text).toContain("/tmp/backup-20261230");
  expect(text).toContain("登录凭据");
  const apply = applyBody as Record<string, unknown> | null;
  expect(apply?.path).toBe("legacy");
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
  expect(app.texts().join(" ")).toContain("legacy import endpoint is not available");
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
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    network: settingsBaseRoutes({
      [`GET ${API}/api/v1/auth/status`]: {
        body: {
          authEnabled: true,
          loggedIn: false,
          passwordSet: false,
          passwordChangeable: true,
          setupState: "enabled",
        },
      },
      [`POST ${API}/api/v1/auth/settings`]: (request: { body: string }) => {
        settingsBody = JSON.parse(request.body);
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
        return { body: { ok: true, authEnabled: true } };
      },
    }),
  });
  await app.type("label:全局搜索", "登录");
  await app.submit("label:全局搜索");
  await app.waitFor("设置管理员密码");
  await app.type("label:管理员密码", "setup-secret");
  await app.type("label:确认密码", "setup-secret");
  await app.press("label:设置管理员密码");
  await app.waitFor("管理员密码已设置，登录成功");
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
  expect(app.texts().join(" ")).not.toContain("策略问股不可用 · 该功能插件已禁用");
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
  expect(text).toContain("LLM Provider");
  expect(text).toContain("openai");
  expect(text).not.toContain("no custom strategy store");
  expect(text).not.toContain("watchlist");
  await app.press("label:确认导入旧数据");
  await app.waitFor("旧数据导入完成");
  text = app.texts().join(" ").replace(/\s+/g, " ");
  expect(text).toContain("登录凭据");
  expect(text).toContain("已跳过");
  expect(text).not.toContain("oauth");
});
