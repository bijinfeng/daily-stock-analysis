import { expect, test } from "nsh/test";
import { captureVisual } from "./VisualTestCapture";
import { API, cash, ledgerRoutes, launch, ledger, fill, writes } from "./PortfolioLedgerActions.support";

for (const kind of ["现金流水", "公司行动"]) {
  test(`ledger ${kind} has compact list, confirmation cancellation and exact create payload`, async () => {
    const app = await launch();
    await ledger(app, kind);
    if (kind === "公司行动") expect(app.texts().join(" ")).toContain("每股分红 未提供");
    await fill(app, kind);
    await app.press("label:保存账本记录");
    expect(writes(app).length).toBe(0);
    expect(app.texts().join(" ")).toContain("历史持仓与现金会重新计算");
    await app.press("label:取消账本确认");
    expect(writes(app).length).toBe(0);
    const readsBeforeWrite = app.requests().filter(r => r.method === "GET");
    await app.press("label:保存账本记录");
    await app.press("label:确认账本写入");
    await app.waitFor("已写入；相关数据已刷新");
    expect(writes(app).length).toBe(1);
    const body = JSON.parse(writes(app)[0]!.body!);
    expect(body).toEqual(kind === "现金流水" ? { account_id: 1, event_date: "2027-01-01", direction: "in", currency: "USD", amount: 12.5 } : { account_id: 1, effective_date: "2027-01-01", symbol: "AAPL", market: "cn", currency: "USD", action_type: "cash_dividend", cash_dividend_per_share: 12.5 });
    for (const path of ["accounts", "snapshot?cost_method=fifo", "risk?cost_method=fifo", "trades?page=1&page_size=20", "cash-ledger?page=1&page_size=20", "corporate-actions?page=1&page_size=20"]) expect(app.requests().filter(r => r.url === `${API}/${path}`).length > readsBeforeWrite.filter(r => r.url === `${API}/${path}`).length).toBe(true);
  });
  test(`ledger ${kind} delete is confirmed, cancellable and single-shot`, async () => {
    const route = kind === "现金流水" ? "cash-ledger/71" : "corporate-actions/81";
    const app = await launch({ [`DELETE ${API}/${route}`]: { body: { deleted: 1 }, delay: 10000 } });
    await ledger(app, kind);
    await app.press(`label:删除账本记录 ${kind === "现金流水" ? 71 : 81}`);
    await app.press("label:取消账本确认");
    expect(writes(app).length).toBe(0);
    await app.press(`label:删除账本记录 ${kind === "现金流水" ? 71 : 81}`);
    await app.press("label:确认账本写入");
    expect(writes(app).length).toBe(1);
    expect(writes(app)[0]!.url).toBe(`${API}/${route}`);
    expect(app.enabled("label:新增" + kind)).toBe(false);
    await app.wait(10000);
    await app.waitFor("已删除；相关数据已刷新");
    expect(writes(app).length).toBe(1);
  });
}
for (const fixture of [
  { label: "账本日期", value: "2027-02-29", message: "请输入有效日期（YYYY-MM-DD）" },
  { label: "账本日期", value: "2027-13-01", message: "请输入有效日期（YYYY-MM-DD）" },
  { label: "账本币种", value: "U1", message: "币种须为 3–8 位英文字母" },
  { label: "账本数值", value: "Infinity", message: "金额必须为大于 0 的有限数值" },
  { label: "账本数值", value: "0", message: "金额必须为大于 0 的有限数值" },
]) test(`cash rejects ${fixture.label} ${fixture.value} without write`, async () => {
  const app = await launch(); await ledger(app); await fill(app);
  await app.clear(`label:${fixture.label}`);
  await app.type(`label:${fixture.label}`, fixture.value);
  await app.press("label:保存账本记录");
  await app.waitFor(fixture.message);
  expect(writes(app).length).toBe(0);
});
test("ledger requires active account and nonempty action code", async () => {
  const app = await launch(); await ledger(app, "公司行动");
  await app.press("label:新增公司行动");
  await app.press("label:保存账本记录");
  await app.waitFor("请选择有效的启用账户");
  await app.press("label:账本账户"); await app.press("华泰主账户");
  await app.press("label:保存账本记录");
  await app.waitFor("请输入股票代码");
  expect(writes(app).length).toBe(0);
});
test("cash out sends out and split sends ratio with selected market", async () => {
  const app = await launch(); await ledger(app); await fill(app);
  await app.press("label:现金方向"); await app.press("支出 / 取出");
  await app.press("label:保存账本记录"); await app.press("label:确认账本写入");
  await app.waitFor("已写入；相关数据已刷新");
  expect(JSON.parse(writes(app)[0]!.body!).direction).toBe("out");
  await app.press("label:关闭账本"); await ledger(app, "公司行动"); await fill(app, "公司行动");
  await app.press("label:行动类型"); await app.press("拆股 / 合股");
  await app.press("label:行动市场"); await app.press("日股");
  await app.clear("label:账本数值"); await app.type("label:账本数值", "0"); await app.press("label:保存账本记录");
  await app.waitFor("拆股比例必须为大于 0 的有限数值");
  await app.clear("label:账本数值"); await app.type("label:账本数值", "2"); await app.press("label:保存账本记录"); await app.press("label:确认账本写入");
  await app.waitFor("已写入；相关数据已刷新");
  const body = JSON.parse(writes(app)[1]!.body!);
  expect(body.split_ratio).toBe(2); expect(body.market).toBe("jp"); expect(body.cash_dividend_per_share).toBe(undefined);
});
for (const status of [400, 422, 501, 503]) test(`ledger retains input and actual error code for HTTP ${status}`, async () => {
  const app = await launch({ [`POST ${API}/cash-ledger`]: { status, body: { error: "synthetic_unsupported", message: "此操作暂不支持" } } });
  await ledger(app); await fill(app); await app.press("label:保存账本记录"); await app.press("label:确认账本写入");
  await app.waitFor("此操作暂不支持（synthetic_unsupported，HTTP " + status + "）");
  expect(app.value("label:账本数值")).toBe("12.5");
  expect(app.enabled("label:保存账本记录")).toBe(status < 500);
  expect(writes(app).length).toBe(1);
});
test("write success and read failure are distinct, recovery only reads", async () => {
  const app = await launch({ [`GET ${API}/risk?cost_method=fifo`]: { status: 503, body: { error: "risk_offline", message: "风险读取失败" } } });
  await ledger(app); await fill(app); await app.press("label:保存账本记录"); await app.press("label:确认账本写入");
  await app.waitFor("已写入，但刷新失败；请仅重试读取，勿重复提交");
  expect(app.enabled("label:保存账本记录")).toBe(false);
  await app.press("label:重试账本读取");
  expect(writes(app).length).toBe(1);
  expect(app.texts().join(" ")).toContain("risk_offline");
});
test("ambiguous write response is protected and GET reconciliation never replays", async () => {
  const app = await launch({ [`POST ${API}/cash-ledger`]: { body: "not json" } });
  await ledger(app); await fill(app); await app.press("label:保存账本记录"); await app.press("label:确认账本写入");
  await app.waitFor("写入结果不确定；请先核对流水，勿重复提交");
  expect(app.enabled("label:保存账本记录")).toBe(false);
  await app.press("label:重试账本读取");
  expect(writes(app).length).toBe(1);
  expect(app.enabled("label:保存账本记录")).toBe(false);
});
test("delayed create prevents repeats and closing dialog hides stale completion", async () => {
  const app = await launch({ [`POST ${API}/cash-ledger`]: { body: { id: 72 }, delay: 10000 } });
  await ledger(app); await fill(app); await app.press("label:保存账本记录"); await app.press("label:确认账本写入");
  expect(app.enabled("label:保存账本记录")).toBe(false);
  expect(app.enabled("label:账本数值")).toBe(false);
  await app.press("label:关闭账本");
  await ledger(app, "公司行动");
  expect(app.enabled("label:新增公司行动")).toBe(false);
  await app.wait(10000);
  expect(app.shows("已写入；相关数据已刷新")).toBe(false);
  expect(writes(app).length).toBe(1);
});
test("ledger refresh preserves missing FX and unknown snapshot values", async () => {
  const previous = ledgerRoutes[`GET ${API}/snapshot?cost_method=fifo`]!.body as Record<string, unknown>;
  const app = await launch({ [`GET ${API}/snapshot?cost_method=fifo`]: { body: { ...previous, total_cash: null, total_equity: null, data_quality: "incomplete", fx_stale: true,
    accounts: (previous.accounts as Record<string, unknown>[]).map(account => ({ ...account, total_cash: null, total_equity: null, fx_stale: true })) } } });
  await ledger(app); await fill(app); await app.press("label:保存账本记录"); await app.press("label:确认账本写入");
  await app.waitFor("已写入；相关数据已刷新"); await app.press("label:关闭账本");
  expect(app.texts("label:总权益金额")).toEqual(["—"]);
  expect(app.texts().join(" ")).toContain("总权益 — 现金 —");
  expect(app.texts().join(" ")).toContain("汇率数据可能过期");
});
test("selecting ledger account applies its market and currency defaults", async () => {
  const app = await launch({ [`GET ${API}/accounts`]: { body: { accounts: [{ id: 1, name: "华泰主账户", market: "jp", base_currency: "JPY", is_active: true }] } } });
  await ledger(app, "公司行动"); await app.press("label:新增公司行动");
  await app.press("label:账本账户"); await app.press("华泰主账户");
  expect(app.value("label:账本币种")).toBe("JPY");
  expect(app.texts("label:行动市场").join(" ")).toContain("日股");
});
test("successful mutation refreshes visible ledger even if risk read fails", async () => {
  let created = false;
  const app = await launch({
    [`POST ${API}/cash-ledger`]: () => { created = true; return { body: { id: 72 } }; },
    [`GET ${API}/cash-ledger?page=1&page_size=20`]: () => ({ body: { items: [{ ...cash, note: created ? "fresh ledger after write" : "old ledger" }], total: 1 } }),
    [`GET ${API}/risk?cost_method=fifo`]: { status: 503, body: { error: "risk_offline", message: "风险读取失败" } },
  });
  await ledger(app); await fill(app); await app.press("label:保存账本记录"); await app.press("label:确认账本写入");
  await app.waitFor("已写入，但刷新失败；请仅重试读取，勿重复提交");
  await app.waitFor("fresh ledger after write");
  expect(writes(app).length).toBe(1);
});
test("confirmation describes backend same-day cash then action then trade replay", async () => {
  const app = await launch(); await ledger(app); await fill(app);
  await app.press("label:保存账本记录");
  expect(app.texts().join(" ")).toContain("同日先现金流水、再公司行动、再交易");
  await app.press("label:取消账本确认");
  await app.press("label:关闭账本");
  expect(writes(app).length).toBe(0);
});
test("ambiguous write can only unlock a fresh form after explicit read reconciliation", async () => {
  const app = await launch({ [`POST ${API}/cash-ledger`]: { body: "not json" } });
  await ledger(app); await fill(app); await app.press("label:保存账本记录"); await app.press("label:确认账本写入");
  await app.waitFor("写入结果不确定；请先核对流水，勿重复提交");
  expect(app.shows("label:已核对开始新记录")).toBe(false);
  await app.press("label:重试账本读取");
  await app.press("label:已核对开始新记录");
  expect(writes(app).length).toBe(1);
  await app.press("label:新增现金流水");
  expect(app.value("label:账本数值")).toBe("");
});
test("inactive accounts are not offered for ledger writes", async () => {
  const app = await launch({ [`GET ${API}/accounts`]: { body: { accounts: [{ id: 1, name: "华泰主账户", is_active: false, market: "cn", base_currency: "CNY" }] } } });
  await ledger(app); await app.press("label:新增现金流水");
  await app.press("label:保存账本记录"); await app.waitFor("请选择有效的启用账户");
  expect(writes(app).length).toBe(0);
});
for (const number of ["0", ""]) test(`dividend ${number || "omitted"} preserves zero versus unknown`, async () => {
  const app = await launch(); await ledger(app, "公司行动"); await fill(app, "公司行动");
  await app.clear("label:账本数值"); if (number) await app.type("label:账本数值", number);
  await app.press("label:保存账本记录");
  expect(app.texts().join(" ")).toContain(`每股分红 ${number || "未提供"}`);
  await app.press("label:确认账本写入"); await app.waitFor("已写入；相关数据已刷新");
  expect(JSON.parse(writes(app)[0]!.body!).cash_dividend_per_share).toBe(number ? 0 : undefined);
});
for (const number of ["-1", "NaN", "Infinity"]) test(`dividend rejects ${number}`, async () => {
  const app = await launch(); await ledger(app, "公司行动"); await fill(app, "公司行动");
  await app.clear("label:账本数值"); await app.type("label:账本数值", number);
  await app.press("label:保存账本记录"); await app.waitFor("每股分红必须为大于等于 0 的有限数值");
  expect(writes(app).length).toBe(0);
});
test("zero-row delete response is not reported as a successful deletion", async () => {
  const app = await launch({ [`DELETE ${API}/cash-ledger/71`]: { body: { deleted: 0 } } });
  await ledger(app); await app.press("label:删除账本记录 71"); await app.press("label:确认账本写入");
  await app.waitFor("写入结果不确定；请先核对流水，勿重复提交");
  expect(app.shows("已删除；相关数据已刷新")).toBe(false);
  expect(writes(app).length).toBe(1);
});
test("definite delete failure preserves row and requires confirmation again", async () => {
  const app = await launch({ [`DELETE ${API}/cash-ledger/71`]: { status: 404, body: { error: "entry_missing", message: "记录不存在" } } });
  await ledger(app); await app.press("label:删除账本记录 71"); await app.press("label:确认账本写入");
  await app.waitFor("记录不存在（entry_missing，HTTP 404）");
  expect(app.shows("label:删除账本记录 71")).toBe(true);
  await app.press("label:删除账本记录 71");
  expect(writes(app).length).toBe(1);
  await app.press("label:取消账本确认"); expect(writes(app).length).toBe(1);
});
test("account-scoped pagination sends actual page and refreshes that page after delete", async () => {
  const app = await launch({
    [`GET ${API}/snapshot?account_id=1&cost_method=fifo`]: ledgerRoutes[`GET ${API}/snapshot?cost_method=fifo`]!,
    [`GET ${API}/risk?account_id=1&cost_method=fifo`]: ledgerRoutes[`GET ${API}/risk?cost_method=fifo`]!,
    [`GET ${API}/cash-ledger?account_id=1&page=1&page_size=20`]: { body: { items: [cash], total: 21 } },
    [`GET ${API}/cash-ledger?account_id=1&page=2&page_size=20`]: { body: { items: [{ ...cash, id: 73 }], total: 21 } },
    [`GET ${API}/corporate-actions?account_id=1&page=1&page_size=20`]: { body: { items: [], total: 0 } },
    [`GET ${API}/trades?account_id=1&page=1&page_size=20`]: { body: { items: [], total: 0 } },
    [`DELETE ${API}/cash-ledger/73`]: { body: { deleted: 1 } },
  });
  // Select account only after moving off snapshot to avoid constructing incomplete fixture snapshots.
  await app.press("role:tab[交易流水]");
  await app.press("label:持仓账户"); await app.press("华泰主账户"); await ledger(app);
  await app.press("label:账本下一页"); await app.waitFor("label:删除账本记录 73");
  await app.press("label:删除账本记录 73"); await app.press("label:确认账本写入");
  await app.waitFor("已删除；相关数据已刷新");
  expect(app.requests().filter(r => r.url === `${API}/cash-ledger?account_id=1&page=2&page_size=20`).length).toBe(2);
});
test("delayed rejected write cannot leak feedback after account and detail switching", async () => {
  const app = await launch({ [`POST ${API}/cash-ledger`]: { status: 422, body: { error: "old_context", message: "旧账户错误" }, delay: 10000 },
    [`GET ${API}/snapshot?account_id=1&cost_method=fifo`]: ledgerRoutes[`GET ${API}/snapshot?cost_method=fifo`]!,
    [`GET ${API}/risk?account_id=1&cost_method=fifo`]: ledgerRoutes[`GET ${API}/risk?cost_method=fifo`]!,
    [`GET ${API}/trades?account_id=1&page=1&page_size=20`]: { body: { items: [], total: 0 } },
    [`GET ${API}/cash-ledger?account_id=1&page=1&page_size=20`]: { body: { items: [cash], total: 1 } },
  });
  await ledger(app); await fill(app); await app.press("label:保存账本记录"); await app.press("label:确认账本写入");
  await app.press("label:关闭账本");
  await app.press("role:tab[交易流水]");
  await app.press("label:持仓账户"); await app.press("华泰主账户");
  await ledger(app);
  await app.wait(10000);
  expect(app.texts().join(" ")).not.toContain("旧账户错误");
  expect(writes(app).length).toBe(1);
});
for (const color of ["light", "dark"] as const) for (const size of [{ width: 1280, height: 820 }, { width: 960, height: 640 }]) {
  test(`ledger focused capture ${color} ${size.width}x${size.height}`, async () => {
    const app = await launch({}, size.width, size.height, color);
    expect(app.layout("label:账本操作")?.height).toBe(28);
    expect(app.layout("label:账本操作")?.clipped).toBe(false);
    await app.press("label:账本操作");
    await captureVisual(app, `/private/tmp/portfolio-ledger-${color}-${size.width}-menu.png`);
    await app.press("label:查看公司行动"); await app.waitFor("label:公司行动记录");
    await captureVisual(app, `/private/tmp/portfolio-ledger-${color}-${size.width}-list.png`);
    await fill(app, "公司行动");
    expect(app.layout("label:关闭账本")?.clipped).toBe(false);
    expect(app.layout("label:账本数值")?.height).toBe(28);
    await captureVisual(app, `/private/tmp/portfolio-ledger-${color}-${size.width}-form.png`);
    await app.press("label:保存账本记录");
    expect(app.layout("label:确认账本写入")?.clipped).toBe(false);
    await captureVisual(app, `/private/tmp/portfolio-ledger-${color}-${size.width}-confirm.png`);
    await app.press("label:取消账本确认"); await app.press("label:关闭账本");
    expect(writes(app).length).toBe(0);
  });
}
test("reconciliation before an uncertain operation cannot unlock it", async () => {
  const app = await launch({ [`POST ${API}/cash-ledger`]: { body: "not json" } });
  await ledger(app);
  await app.press("label:重试账本读取");
  await fill(app); await app.press("label:保存账本记录"); await app.press("label:确认账本写入");
  await app.waitFor("写入结果不确定；请先核对流水，勿重复提交");
  expect(app.shows("label:已核对开始新记录")).toBe(false);
  await app.press("label:重试账本读取");
  await app.waitFor("label:已核对开始新记录");
  expect(writes(app).length).toBe(1);
});

test("uncertain submitted account cannot be reconciled by another ledger or account", async () => {
  const app = await launch({
    [`POST ${API}/cash-ledger`]: { body: "not json" },
    [`GET ${API}/accounts`]: { body: { accounts: [
      { id: 1, name: "华泰主账户", market: "cn", base_currency: "CNY", is_active: true },
      { id: 2, name: "第二账户", market: "us", base_currency: "USD", is_active: true },
    ] } },
    [`GET ${API}/cash-ledger?account_id=2&page=1&page_size=20`]: { body: { items: [], total: 0 } },
    [`GET ${API}/cash-ledger?account_id=1&page=1&page_size=20`]: { body: { items: [cash], total: 1 } },
    [`GET ${API}/snapshot?account_id=2&cost_method=fifo`]: ledgerRoutes[`GET ${API}/snapshot?cost_method=fifo`]!,
    [`GET ${API}/risk?account_id=2&cost_method=fifo`]: ledgerRoutes[`GET ${API}/risk?cost_method=fifo`]!,
    [`GET ${API}/trades?account_id=2&page=1&page_size=20`]: { body: { items: [], total: 0 } },
    [`GET ${API}/corporate-actions?account_id=2&page=1&page_size=20`]: { body: { items: [], total: 0 } },
  });
  await ledger(app); await fill(app); await app.press("label:保存账本记录"); await app.press("label:确认账本写入");
  await app.waitFor("写入结果不确定；请先核对流水，勿重复提交");
  await app.press("label:关闭账本"); await ledger(app, "公司行动");
  await app.press("label:重试账本读取");
  expect(app.shows("label:已核对开始新记录")).toBe(false);
  await app.press("label:关闭账本"); await app.press("role:tab[交易流水]");
  await app.press("label:持仓账户"); await app.press("第二账户"); await ledger(app);
  await app.press("label:重试账本读取");
  expect(app.shows("label:已核对开始新记录")).toBe(false);
  expect(app.enabled("label:新增现金流水")).toBe(false);
  await app.press("label:关闭账本"); await app.press("label:持仓账户"); await app.press("全部账户"); await ledger(app);
  const reads = app.requests().filter(r => r.url === `${API}/cash-ledger?account_id=1&page=1&page_size=20`).length;
  await app.press("label:重试账本读取"); await app.waitFor("label:已核对开始新记录");
  expect(app.requests().filter(r => r.url === `${API}/cash-ledger?account_id=1&page=1&page_size=20`).length > reads).toBe(true);
  await app.press("label:已核对开始新记录");
  expect(app.enabled("label:新增现金流水")).toBe(true);
  expect(writes(app).length).toBe(1);
});

for (const kind of ["现金流水", "公司行动"]) test(`delayed ${kind} success refreshes the reopened mounted list`, async () => {
  const path = kind === "现金流水" ? "cash-ledger" : "corporate-actions";
  const row = kind === "现金流水" ? cash : { ...cash, id: 81, effective_date: "2027-01-01", symbol: "AAPL", market: "us", action_type: "cash_dividend", cash_dividend_per_share: 0 };
  let created = false;
  const app = await launch({
    [`POST ${API}/${path}`]: async () => { created = true; return { body: { id: 92 }, delay: 10000 }; },
    [`GET ${API}/${path}?page=1&page_size=20`]: () => ({ body: { items: created ? [row, { ...row, id: 92, note: "new committed row" }] : [row], total: created ? 2 : 1 } }),
  });
  await ledger(app, kind); await fill(app, kind); await app.press("label:保存账本记录"); await app.press("label:确认账本写入");
  // The server commits after the reopened dialog's initial GET, not when POST is received.
  created = false;
  await app.press("label:关闭账本"); await ledger(app, kind);
  expect(app.shows("label:删除账本记录 92")).toBe(false);
  created = true;
  await app.wait(10000);
  await app.waitFor("label:删除账本记录 92");
  expect(app.shows("已写入；相关数据已刷新")).toBe(false);
  expect(writes(app).length).toBe(1);
});

for (const failed of ["snapshot", "risk"]) test(`failed post-write ${failed} remains visibly stale across close and scope switches`, async () => {
  let fail = false;
  const app = await launch({
    [`POST ${API}/cash-ledger`]: () => { fail = true; return { body: { id: 72 } }; },
    [`GET ${API}/${failed}?cost_method=fifo`]: () => fail ? { status: 503, body: { error: `${failed}_offline`, message: "写后读取失败" } } : ledgerRoutes[`GET ${API}/${failed}?cost_method=fifo`]!,
    [`GET ${API}/snapshot?account_id=1&cost_method=fifo`]: ledgerRoutes[`GET ${API}/snapshot?cost_method=fifo`]!,
    [`GET ${API}/risk?account_id=1&cost_method=fifo`]: ledgerRoutes[`GET ${API}/risk?cost_method=fifo`]!,
    [`GET ${API}/snapshot?account_id=1&cost_method=avg`]: ledgerRoutes[`GET ${API}/snapshot?cost_method=fifo`]!,
    [`GET ${API}/risk?account_id=1&cost_method=avg`]: ledgerRoutes[`GET ${API}/risk?cost_method=fifo`]!,
    [`GET ${API}/trades?account_id=1&page=1&page_size=20`]: { body: { items: [], total: 0 } },
  });
  await ledger(app); await fill(app); await app.press("label:保存账本记录"); await app.press("label:确认账本写入");
  await app.waitFor("已写入，但刷新失败；请仅重试读取，勿重复提交"); await app.press("label:关闭账本");
  expect(app.texts().join(" ")).toContain("当前数值可能过期");
  expect(app.texts().join(" ")).toContain(`${failed}_offline`);
  expect(app.texts().join(" ")).not.toContain("更新于");
  await app.press("label:持仓账户"); await app.press("华泰主账户");
  expect(app.texts().join(" ")).toContain("全部账户 · fifo");
  await app.press("label:成本法"); await app.press("加权平均");
  expect(app.texts().join(" ")).toContain("全部账户 · fifo");
  await app.press("label:成本法"); await app.press("FIFO 先进先出");
  await app.press("label:持仓账户"); await app.press("全部账户");
  expect(app.texts().join(" ")).toContain("当前数值可能过期");
  fail = false;
  await app.press("label:重试持仓账本读取 all|fifo");
  expect(app.texts().join(" ")).not.toContain("当前数值可能过期");
  expect(app.texts().join(" ")).toContain("更新于");
  expect(writes(app).length).toBe(1);
});

test("uncertain backdated write permits read pagination and invalidates page reconciliation", async () => {
  const app = await launch({
    [`POST ${API}/cash-ledger`]: { body: "not json" },
    [`GET ${API}/cash-ledger?page=1&page_size=20`]: { body: { items: [cash], total: 21 } },
    [`GET ${API}/cash-ledger?page=2&page_size=20`]: { body: { items: [{ ...cash, id: 73, note: "backdated row" }], total: 21 } },
    [`GET ${API}/cash-ledger?account_id=1&page=1&page_size=20`]: { body: { items: [cash], total: 21 } },
    [`GET ${API}/cash-ledger?account_id=1&page=2&page_size=20`]: { body: { items: [{ ...cash, id: 73 }], total: 21 } },
  });
  await ledger(app); await fill(app); await app.press("label:保存账本记录"); await app.press("label:确认账本写入");
  await app.waitFor("写入结果不确定；请先核对流水，勿重复提交");
  expect(app.enabled("label:账本下一页")).toBe(true);
  await app.press("label:重试账本读取"); await app.waitFor("label:已核对开始新记录");
  await app.press("label:账本下一页"); await app.waitFor("backdated row");
  expect(app.shows("label:已核对开始新记录")).toBe(false);
  expect(app.enabled("label:删除账本记录 73")).toBe(false);
  await app.press("label:重试账本读取"); await app.waitFor("label:已核对开始新记录");
  expect(writes(app).length).toBe(1);
});

for (const kind of ["现金流水", "公司行动"]) test(`${kind} stateful create adds a row and deleting the last page clamps to remaining rows`, async () => {
  const path = kind === "现金流水" ? "cash-ledger" : "corporate-actions";
  const row = kind === "现金流水" ? cash : { ...cash, effective_date: "2027-01-01", symbol: "AAPL", market: "us", action_type: "cash_dividend", cash_dividend_per_share: 0 };
  let rows = Array.from({ length: 20 }, (_, index) => ({ ...row, id: 100 + index, note: `remaining row ${index}` }));
  const app = await launch({
    [`POST ${API}/${path}`]: () => { rows.push({ ...row, id: 120, note: "created last row" }); return { body: { id: 120 } }; },
    [`GET ${API}/${path}?page=1&page_size=20`]: () => ({ body: { items: rows.slice(0, 20), total: rows.length } }),
    [`GET ${API}/${path}?page=2&page_size=20`]: () => ({ body: { items: rows.slice(20), total: rows.length } }),
    [`DELETE ${API}/${path}/120`]: () => { rows = rows.filter(row => row.id !== 120); return { body: { deleted: 1 } }; },
  });
  await ledger(app, kind); await fill(app, kind); await app.press("label:保存账本记录"); await app.press("label:确认账本写入");
  await app.waitFor("已写入；相关数据已刷新");
  await app.press("label:账本下一页"); await app.waitFor("created last row");
  await app.press("label:删除账本记录 120"); await app.press("label:确认账本写入");
  await app.waitFor("已删除；相关数据已刷新");
  await app.waitFor("remaining row 0");
  expect(app.shows("label:删除账本记录 120")).toBe(false);
  expect(app.texts().join(" ")).toContain("第 1 / 1 页");
  expect(app.shows("暂无账本记录")).toBe(false);
  expect(writes(app).length).toBe(2);
});

for (const color of ["light", "dark"] as const) for (const size of [{ width: 1280, height: 820 }, { width: 960, height: 640 }]) {
  test(`ledger protection and stale capture ${color} ${size.width}x${size.height}`, async () => {
    let submissions = 0;
    const app = await launch({
      [`POST ${API}/cash-ledger`]: () => { submissions += 1; return { body: submissions === 1 ? "not json" : { id: 72 } }; },
      [`GET ${API}/risk?cost_method=fifo`]: () => submissions > 1 ? { status: 503, body: { error: "risk_offline", message: "风险读取失败" } } : ledgerRoutes[`GET ${API}/risk?cost_method=fifo`]!,
    }, size.width, size.height, color);
    await ledger(app); await fill(app); await app.press("label:保存账本记录"); await app.press("label:确认账本写入");
    await app.waitFor("写入结果不确定；请先核对流水，勿重复提交");
    expect(app.enabled("label:保存账本记录")).toBe(false);
    expect(app.layout("label:关闭账本")?.clipped).toBe(false);
    await captureVisual(app, `/private/tmp/portfolio-ledger-${color}-${size.width}-protected.png`);
    await app.press("label:重试账本读取"); await app.waitFor("label:已核对开始新记录");
    await app.scroll("label:已核对开始新记录", 300);
    expect(app.layout("label:已核对开始新记录")?.clipped).toBe(false);
    await captureVisual(app, `/private/tmp/portfolio-ledger-${color}-${size.width}-reconciled.png`);
    await app.press("label:已核对开始新记录"); await fill(app); await app.press("label:保存账本记录"); await app.press("label:确认账本写入");
    await app.waitFor("已写入，但刷新失败；请仅重试读取，勿重复提交");
    await captureVisual(app, `/private/tmp/portfolio-ledger-${color}-${size.width}-read-error.png`);
    await app.press("label:关闭账本");
    expect(app.shows("label:重试持仓账本读取 all|fifo")).toBe(true);
    expect(app.layout("label:重试持仓账本读取 all|fifo")?.clipped).toBe(false);
    await captureVisual(app, `/private/tmp/portfolio-ledger-${color}-${size.width}-stale.png`);
    expect(writes(app).length).toBe(2);
  });
}

for (const kind of ["现金流水", "公司行动"]) for (const operation of ["create", "delete"]) {
  test(`pending page reads block reopened ${kind} ${operation} until a fresh post-write refresh is possible`, async () => {
    const path = kind === "现金流水" ? "cash-ledger" : "corporate-actions";
    const row = kind === "现金流水" ? cash : { ...cash, id: 81, effective_date: "2027-01-01", symbol: "AAPL", market: "us", action_type: "cash_dividend", cash_dividend_per_share: 0 };
    let rows = [row, { ...row, id: 93, note: "remaining ledger row" }];
    let delayNextRisk = false;
    const scoped = operation === "delete";
    const app = await launch({
      [`GET ${API}/risk?cost_method=fifo`]: () => {
        const delay = delayNextRisk ? 10000 : 0;
        delayNextRisk = false;
        return { ...ledgerRoutes[`GET ${API}/risk?cost_method=fifo`]!, delay };
      },
      [`GET ${API}/${path}?page=1&page_size=20`]: () => ({ body: { items: [...rows], total: rows.length } }),
      [`GET ${API}/${path}?account_id=1&page=1&page_size=20`]: () => ({ body: { items: [...rows], total: rows.length } }),
      [`GET ${API}/snapshot?account_id=1&cost_method=fifo`]: ledgerRoutes[`GET ${API}/snapshot?cost_method=fifo`]!,
      [`GET ${API}/risk?account_id=1&cost_method=fifo`]: ledgerRoutes[`GET ${API}/risk?cost_method=fifo`]!,
      [`GET ${API}/trades?account_id=1&page=1&page_size=20`]: { body: { items: [], total: 0 } },
      [`POST ${API}/${path}`]: () => { rows = [...rows, { ...row, id: 92, note: "post-write ledger row" }]; return { body: { id: 92 } }; },
      [`DELETE ${API}/${path}/${row.id}`]: () => { rows = rows.filter(item => item.id !== row.id); return { body: { deleted: 1 } }; },
    });
    await ledger(app, kind);
    delayNextRisk = true;
    await app.press("label:重试账本读取");
    await app.press("label:关闭账本");
    if (scoped) {
      await app.press("role:tab[交易流水]");
      await app.press("label:持仓账户"); await app.press("华泰主账户");
    }
    await ledger(app, kind);
    // The new dialog has no local read in flight, but the old page-level read still owns freshness.
    expect(app.enabled(`label:新增${kind}`)).toBe(false);
    expect(app.enabled(`label:删除账本记录 ${row.id}`)).toBe(false);
    await expect(app.press(`label:新增${kind}`)).rejects.toMatchObject({ code: "ERR_NSH_TEST_DISABLED" });
    await expect(app.press(`label:删除账本记录 ${row.id}`)).rejects.toMatchObject({ code: "ERR_NSH_TEST_DISABLED" });
    expect(app.shows("label:确认账本写入")).toBe(false);
    expect(writes(app).length).toBe(0);
    // Read-only actions remain available after reopening, including in another account scope.
    expect(app.enabled("label:重试账本读取")).toBe(true);
    await app.press("label:重试账本读取");
    expect(app.enabled(`label:新增${kind}`)).toBe(false);
    expect(app.enabled(`label:删除账本记录 ${row.id}`)).toBe(false);
    expect(writes(app).length).toBe(0);
    await app.wait(10000);
    expect(app.enabled(`label:新增${kind}`)).toBe(true);
    expect(app.enabled(`label:删除账本记录 ${row.id}`)).toBe(true);
    const beforeWrite = app.requests().filter(request => request.method === "GET");
    if (operation === "create") {
      await fill(app, kind); await app.press("label:保存账本记录");
    } else await app.press(`label:删除账本记录 ${row.id}`);
    expect(app.enabled("label:确认账本写入")).toBe(true);
    await app.press("label:确认账本写入");
    await app.waitFor(operation === "create" ? "已写入；相关数据已刷新" : "已删除；相关数据已刷新");
    expect(writes(app).length).toBe(1);
    expect(writes(app)[0]!.method).toBe(operation === "create" ? "POST" : "DELETE");
    if (operation === "create") await app.waitFor("post-write ledger row");
    else {
      expect(app.shows(`label:删除账本记录 ${row.id}`)).toBe(false);
      await app.waitFor("remaining ledger row");
    }
    const scope = scoped ? "account_id=1&" : "";
    for (const readPath of ["accounts", `snapshot?${scope}cost_method=fifo`, `risk?${scope}cost_method=fifo`, `trades?${scope}page=1&page_size=20`, `cash-ledger?${scope}page=1&page_size=20`, `corporate-actions?${scope}page=1&page_size=20`]) {
      expect(app.requests().filter(request => request.url === `${API}/${readPath}`).length > beforeWrite.filter(request => request.url === `${API}/${readPath}`).length).toBe(true);
    }
  });
}

test("ledger list unavailable displays actual code without fabricating empty success", async () => {
  const app = await launch({ [`GET ${API}/cash-ledger?page=1&page_size=20`]: { status: 501, body: { error: "cash_unsupported", message: "现金接口未启用" } } });
  await app.press("label:账本操作"); await app.press("label:查看现金流水");
  await app.waitFor("现金接口未启用（cash_unsupported，HTTP 501）");
  expect(app.shows("暂无账本记录")).toBe(false);
});
