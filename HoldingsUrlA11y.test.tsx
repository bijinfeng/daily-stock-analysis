import { expect, test } from "nsh/test";
import { API, snapshotBody, tradePage, launch, snapshot, latest, reads, writes, ring, tabTo, contained } from "./HoldingsUrlA11y.support";

for (const [requestedPage, total, validPage] of [[2, 10, 1], [99, 41, 3], [99, 0, 1]]) test(`holdings reconciles restored trade page ${requestedPage} against loaded total ${total}`, async () => {
  const app = await launch(`/console/portfolio?tab=trades&account_id=1&page=${requestedPage}#ledger`, {}, false, {
    [`GET ${API}/trades?*`]: request => tradePage(request, total),
  });
  await app.waitUntil(() => latest(app, "trades") === `${API}/trades?account_id=1&page=${validPage}&page_size=20`);
  expect([...new Set(reads(app, "trades").map(r => r.url))]).toEqual([requestedPage, validPage].map(page => `${API}/trades?account_id=1&page=${page}&page_size=20`));
  expect((await snapshot(app)).relative).toBe(`/console/portfolio?tab=trades&account_id=1${validPage === 1 ? "" : `&page=${validPage}`}#ledger`);
  if (total === 0) await app.waitFor("还没有交易记录");
  else {
    await app.waitFor(`共 ${total} 条交易`);
    expect(app.shows("还没有交易记录")).toBe(false);
    expect(app.shows(`第 ${validPage} / ${validPage} 页`)).toBe(true);
  }
  expect(writes(app).length).toBe(0);
});

test("holdings does not reconcile a pending scope using an earlier loaded trade total", async () => {
  let pending = false;
  let release!: () => void;
  const response = new Promise<void>(resolve => { release = resolve; });
  const app = await launch("/console/portfolio?tab=trades&account_id=1#ledger", {}, false, {
    [`GET ${API}/trades?*`]: async request => {
      if (request.url.includes("account_id=2")) { pending = true; await response; }
      return tradePage(request, request.url.includes("account_id=1") ? 0 : 41);
    },
  });
  await app.waitFor("还没有交易记录");
  const count = reads(app, "trades").length;
  await app.host.send("address", { url: "https://app.invalid/console/portfolio?tab=trades&account_id=2&cost_method=avg&as_of=2026-12-02&page=2#ledger", reason: "back" });
  // Native stubs use the system clock, not app.clock; hold the response at an
  // explicit barrier so both renderers assert the same genuinely pending read.
  await app.waitUntil(() => pending);
  expect((await snapshot(app)).relative).toBe("/console/portfolio?tab=trades&account_id=2&cost_method=avg&as_of=2026-12-02&page=2#ledger");
  expect(reads(app, "trades").slice(count).map(r => r.url)).toEqual([`${API}/trades?account_id=2&page=2&page_size=20`]);
  release(); await app.waitFor("共 41 条交易");
  expect(latest(app, "trades")).toBe(`${API}/trades?account_id=2&page=2&page_size=20`);
});

test("holdings ignores a stale out-of-range response after history changes trade scope", async () => {
  const app = await launch("/console/portfolio?tab=trades&account_id=1&page=99#ledger", { clock: {} }, false, {
    [`GET ${API}/trades?*`]: request => ({ ...tradePage(request, request.url.includes("account_id=1") ? 10 : 41), delay: request.url.includes("account_id=1") ? 10000 : 0 }),
  });
  await app.waitUntil(() => latest(app, "trades").includes("page=99"));
  await app.host.send("address", { url: "https://app.invalid/console/portfolio?tab=trades&account_id=2&page=2#ledger", reason: "forward" });
  await app.waitFor("共 41 条交易"); await app.clock!.runFor(10000);
  expect((await snapshot(app)).relative).toBe("/console/portfolio?tab=trades&account_id=2&page=2#ledger");
  expect([...new Set(reads(app, "trades").map(r => r.url))]).toEqual([`${API}/trades?account_id=1&page=99&page_size=20`, `${API}/trades?account_id=2&page=2&page_size=20`]);
});

test("holdings leaves an errored page address intact rather than clamping from stale trade data", async () => {
  const app = await launch("/console/portfolio?tab=trades&account_id=1#ledger", {}, false, {
    [`GET ${API}/trades?*`]: request => request.url.includes("page=99&") ? { status: 503, body: { error: "synthetic_unavailable", message: "trade read failed" } } : tradePage(request, 10),
  });
  await app.waitFor("共 10 条交易");
  await app.host.send("address", { url: "https://app.invalid/console/portfolio?tab=trades&account_id=1&page=99#ledger", reason: "back" });
  await app.waitFor("组合不可用 · 暂不可用");
  expect((await snapshot(app)).relative).toBe("/console/portfolio?tab=trades&account_id=1&page=99#ledger");
  expect(latest(app, "trades")).toBe(`${API}/trades?account_id=1&page=99&page_size=20`);
});

for (const [kind, endpoint] of [["现金流水", "cash-ledger"], ["公司行动", "corporate-actions"]]) test(`holdings history account change closes ${kind} and reopening reads the new account without writes`, async () => {
  const app = await launch("/console/portfolio?account_id=1#ledger"); await app.waitFor("华泰主账户");
  await tabTo(app, "label:账本操作"); await app.keyboard.press("enter"); await app.press(`label:查看${kind}`); await app.waitFor(`label:${kind}记录`);
  expect(latest(app, endpoint)).toBe(`${API}/${endpoint}?account_id=1&page=1&page_size=20`);
  // A pending destructive intent must disappear with the old account's dialog.
  const deleteLabel = `label:删除账本记录 ${kind === "现金流水" ? 71 : 81}`;
  await tabTo(app, deleteLabel); await app.keyboard.press("enter");
  await tabTo(app, "label:取消账本确认"); await app.keyboard.press("enter");
  expect(ring(app, deleteLabel)).toBe(true);
  await app.keyboard.press("enter");
  expect(app.shows("label:确认账本写入")).toBe(true);
  await app.host.send("address", { url: "https://app.invalid/console/portfolio?account_id=2#ledger", reason: "back" });
  await app.waitFor("label:关闭账本", { state: "gone" });
  expect(app.shows("label:确认账本写入")).toBe(false);
  expect(writes(app).length).toBe(0);
  // Re-enter keyboard navigation after the old confirmation and its return
  // target have both unmounted; the existing overlay owns focus restoration.
  await tabTo(app, "label:账本操作");
  expect(ring(app, "label:账本操作")).toBe(true);
  await app.keyboard.press("enter"); await app.press(`label:查看${kind}`); await app.waitFor(`label:${kind}记录`);
  expect(latest(app, endpoint)).toBe(`${API}/${endpoint}?account_id=2&page=1&page_size=20`);
  expect(writes(app).length).toBe(0);
  expect((await snapshot(app)).relative).toBe("/console/portfolio?account_id=2#ledger");
});

// These fail if the page ignores route state, even when the transport accepts any query.
test("holdings refresh restores tab account cost snapshot date and trade page in real GETs", async () => {
  const path = "/console/portfolio?tab=trades&account_id=1&cost_method=avg&as_of=2024-02-29&page=2#ledger";
  let app = await launch(path);
  await app.waitFor("真实持仓");
  expect(app.accessibility("role:tab[交易流水]")?.selected).toBe(true);
  await app.waitFor("label:下一页");
  expect(latest(app, "trades")).toBe("http://127.0.0.1:8000/api/v1/portfolio/trades?account_id=1&page=2&page_size=20");
  for (const endpoint of ["snapshot", "risk"]) {
    expect(latest(app, endpoint)).toContain("account_id=1"); expect(latest(app, endpoint)).toContain("cost_method=avg"); expect(latest(app, endpoint)).toContain("as_of=2024-02-29");
  }
  const relative = (await snapshot(app)).relative; app.dispose(); app = await launch(relative);
  await app.waitFor("label:下一页");
  expect(latest(app, "trades")).toContain("page=2");
  expect(app.value("label:持仓快照日期")).toBe("2024-02-29");
  await app.press("label:下一页");
  expect((await snapshot(app, "page3")).relative).toBe("/console/portfolio?tab=trades&account_id=1&cost_method=avg&as_of=2024-02-29&page=3#ledger");
});

test("holdings login guard and refresh preserve applied GET scope", async () => {
  const path = "/console/portfolio?tab=trades&account_id=1&cost_method=avg&as_of=2026-12-01&page=2#ledger";
  const first = await launch(path, {}, true); await first.waitFor("输入管理员密码");
  const guarded = (await snapshot(first)).relative; first.dispose();
  const app = await launch(guarded, {}, true); await app.waitFor("输入管理员密码");
  await app.type("label:管理员密码", "synthetic-pass"); await app.keyboard.press("enter");
  await app.waitFor("真实持仓");
  expect(app.accessibility("role:tab[交易流水]")?.selected).toBe(true);
  await app.waitFor("label:下一页");
  expect((await snapshot(app)).relative).toBe(path);
  expect(latest(app, "snapshot")).toContain("as_of=2026-12-01");
  expect(latest(app, "trades")).toContain("account_id=1&page=2");
});

test("holdings cost account and date changes reset trade page atomically and keep date off ledger GETs", async () => {
  const app = await launch("/console/portfolio?tab=trades&account_id=1&as_of=2026-12-01&page=3#ledger");
  await app.waitFor("真实持仓"); expect(app.accessibility("role:tab[交易流水]")?.selected).toBe(true);
  await app.waitFor("label:下一页");
  const before = reads(app, "trades").length;
  await app.press("label:成本法"); await app.press("加权平均");
  expect((await snapshot(app, "cost")).relative).toBe("/console/portfolio?tab=trades&account_id=1&cost_method=avg&as_of=2026-12-01#ledger");
  expect(reads(app, "trades").slice(before).every(r => r.url.includes("page=1"))).toBe(true);
  await app.press("label:下一页");
  await app.press("label:持仓账户"); await app.press("全部账户");
  expect((await snapshot(app, "account")).relative).toBe("/console/portfolio?tab=trades&cost_method=avg&as_of=2026-12-01#ledger");
  await app.press("label:下一页");
  await app.clear("label:持仓快照日期"); await app.type("label:持仓快照日期", "2026-12-02"); await app.keyboard.press("enter");
  expect((await snapshot(app, "date")).relative).toBe("/console/portfolio?tab=trades&cost_method=avg&as_of=2026-12-02#ledger");
  await app.press("label:账本操作"); await app.press("label:查看现金流水"); await app.waitFor("label:现金流水记录");
  for (const endpoint of ["trades", "cash-ledger", "corporate-actions"]) expect(reads(app, endpoint).every(r => !r.url.includes("as_of") && !r.url.includes("cost_method"))).toBe(true);
});

test("holdings invalid date remains draft and cannot change applied URL or GET", async () => {
  const app = await launch("/console/portfolio?as_of=2024-02-29"); await app.waitFor("华泰主账户");
  expect(app.value("label:持仓快照日期")).toBe("2024-02-29");
  const count = reads(app, "snapshot").length;
  await app.clear("label:持仓快照日期"); await app.type("label:持仓快照日期", "2026-02-29"); await app.keyboard.press("enter");
  expect((await snapshot(app)).relative).toBe("/console/portfolio?as_of=2024-02-29");
  expect(reads(app, "snapshot").length).toBe(count);
  expect(app.value("label:持仓快照日期")).toBe("2026-02-29");
  expect(app.shows("请输入有效快照日期（YYYY-MM-DD）")).toBe(true);
});

test("holdings address history replaces drafts scope and page while preserving base and hash", async () => {
  const app = await launch("/console/portfolio?as_of=2026-12-01#ledger"); await app.waitFor("华泰主账户");
  await app.type("label:持仓快照日期", "draft");
  await app.host.send("address", { url: "https://app.invalid/console/portfolio?tab=trades&account_id=1&cost_method=avg&as_of=2026-12-02&page=2#ledger", reason: "back" });
  await app.waitUntil(() => latest(app, "trades").includes("page=2"));
  expect(app.value("label:持仓快照日期")).toBe("2026-12-02");
  await app.host.send("address", { url: "https://app.invalid/console/portfolio?as_of=2026-12-01#ledger", reason: "forward" });
  await app.waitUntil(() => latest(app, "snapshot").includes("as_of=2026-12-01"));
  expect(app.accessibility("role:tab[持仓与风险]")?.selected).toBe(true);
  await app.host.send("address", { url: "https://other.invalid/console/portfolio?account_id=9" });
  expect((await snapshot(app)).relative).toBe("/console/portfolio?as_of=2026-12-01#ledger");
});

test("holdings emitting filters excludes unknown sensitive keys and new account mutation drafts", async () => {
  const app = await launch("/console/portfolio?note=private&token=private#ledger"); await app.waitFor("华泰主账户");
  await app.press("label:新建账户"); await app.type("label:账户名称", "private-account"); await app.type("label:券商", "private-broker"); await app.press("label:取消新建账户");
  await app.press("role:tab[交易流水]");
  expect((await snapshot(app)).relative).toBe("/console/portfolio?tab=trades#ledger"); expect(writes(app).length).toBe(0);
});

test("holdings selected account deletion clears URL scope and trade page", async () => {
  const app = await launch("/console/portfolio?account_id=1&page=3&as_of=2026-12-01#ledger"); await app.waitFor("label:删除账户 华泰主账户");
  await app.press("label:删除账户 华泰主账户"); await app.press("label:确认删除账户"); await app.waitFor("label:确认删除账户", { state: "gone" });
  expect((await snapshot(app)).relative).toBe("/console/portfolio?as_of=2026-12-01#ledger");
});

test("holdings ledger recovery preserves dated snapshot scope and ignores stale async completion", async () => {
  let recovery = false;
  const app = await launch("/console/portfolio?as_of=2026-12-01", { clock: {} }, false, {
    [`GET ${API}/snapshot?cost_method=fifo&as_of=2026-12-01`]: () => ({ body: { ...snapshotBody, total_equity: 111 }, delay: recovery ? 10000 : 0 }),
    [`GET ${API}/snapshot?cost_method=fifo&as_of=2026-12-02`]: { body: { ...snapshotBody, total_equity: 222 } },
  });
  await app.waitFor("华泰主账户");
  await app.press("label:账本操作"); await app.press("label:查看现金流水"); await app.waitFor("label:现金流水记录");
  const count = reads(app, "snapshot").length;
  recovery = true;
  await app.press("label:重试账本读取");
  expect(reads(app, "snapshot").length).toBe(count + 1);
  expect(latest(app, "snapshot")).toContain("as_of=2026-12-01");
  expect(latest(app, "risk")).toContain("as_of=2026-12-01");
  await app.host.send("address", { url: "https://app.invalid/console/portfolio?as_of=2026-12-02", reason: "back" });
  await app.waitUntil(() => latest(app, "snapshot").includes("as_of=2026-12-02"));
  await app.clock!.runFor(10000); await app.press("label:关闭账本");
  expect(app.texts("label:总权益金额")).toEqual(["222.00"]);
  expect((await snapshot(app)).relative).toBe("/console/portfolio?as_of=2026-12-02");
  expect(writes(app).length).toBe(0);
});

test("holdings malformed duplicate read fields default safely and clearing date returns latest snapshot", async () => {
  const app = await launch("/console/portfolio?tab=trades&account_id=1&account_id=2&cost_method=bad&as_of=2026-02-29&page=0#ledger");
  await app.waitFor("label:下一页");
  expect(latest(app, "trades")).toBe(`${API}/trades?page=1&page_size=20`);
  expect(latest(app, "snapshot")).toBe(`${API}/snapshot?cost_method=fifo`);
  expect(app.value("label:持仓快照日期")).toBe("");
  await app.type("label:持仓快照日期", "2024-02-29"); await app.keyboard.press("enter");
  expect(latest(app, "snapshot")).toContain("as_of=2024-02-29");
  await app.clear("label:持仓快照日期"); await app.keyboard.press("enter");
  expect((await snapshot(app)).relative).toBe("/console/portfolio?tab=trades#ledger");
  expect(latest(app, "snapshot")).toBe(`${API}/snapshot?cost_method=fifo`);
});

for (const colorScheme of ["light", "dark"] as const) test(`holdings 375px compact keyboard filters tabs dialog cancellation and focus return ${colorScheme}`, async () => {
  const app = await launch("/console/portfolio", { width: 375, height: 640, colorScheme }); await app.waitFor("华泰主账户");
  expect(contained(app.layout("label:持仓快照日期"))).toBe(true);
  for (const label of ["持仓账户", "成本法", "应用快照日期", "持仓横向滚动"]) expect(contained(app.layout(`label:${label}`))).toBe(true);
  await tabTo(app, "label:持仓账户"); expect(app.accessibility("label:持仓账户")?.role).toBe("combobox");
  await app.keyboard.press("space"); expect(app.accessibility("label:持仓账户")?.expanded).toBe(true);
  await app.keyboard.press("down"); await app.keyboard.press("enter");
  await app.keyboard.press("tab"); expect(ring(app, "label:成本法")).toBe(true);
  await app.keyboard.press("space"); await app.keyboard.press("down"); await app.keyboard.press("enter");
  await app.keyboard.press("tab"); expect(ring(app, "label:持仓快照日期")).toBe(true);
  await app.type("label:持仓快照日期", "2024-02-29"); await app.keyboard.press("tab"); expect(ring(app, "label:应用快照日期")).toBe(true); await app.keyboard.press("enter");
  expect((await snapshot(app)).relative).toBe("/console/portfolio?account_id=1&cost_method=avg&as_of=2024-02-29");
  await tabTo(app, "role:tab[持仓与风险]"); await app.keyboard.press("right");
  expect(app.accessibility("role:tab[交易流水]")?.selected).toBe(true);
  await app.waitFor("label:交易横向滚动"); expect(contained(app.layout("label:交易横向滚动"))).toBe(true);
  await tabTo(app, "label:录入交易"); await app.keyboard.press("enter");
  await app.waitFor("label:录入交易对话框"); expect(app.accessibility("label:录入交易对话框")?.role).toBe("dialog"); expect(contained(app.layout("label:录入交易对话框"))).toBe(true);
  await tabTo(app, "label:交易费用");
  const fee = app.layout("label:交易费用");
  expect(!!fee && !fee.clipped && fee.y >= 0 && fee.y + fee.height <= 640).toBe(true);
  await tabTo(app, "label:取消录入交易"); await app.keyboard.press("enter"); await app.waitFor("label:录入交易对话框", { state: "gone" });
  expect(ring(app, "label:录入交易")).toBe(true);
  await app.keyboard.press("enter"); expect(app.shows("label:录入交易对话框")).toBe(true);
  await app.keyboard.press("escape"); await app.waitFor("label:录入交易对话框", { state: "gone" });
  expect(writes(app).length).toBe(0);
});
