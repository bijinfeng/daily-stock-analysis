import { expect, test } from "nsh/test";
import { API, launch, snapshot, tradePage, latest } from "./HoldingsUrlA11y.support";

// Catch automatic reconciliation accidentally using the user-pagination push path.
// These are actual UrlScheme.setUrl records from LegacyRoutesBootstrap, not API writes.
for (const [total, page] of [[41, 3], [10, 1], [0, 1]]) test(`holdings replaces out-of-range trade history for total ${total} so Back can leave`, async () => {
  const previous = "/console/portfolio?account_id=1&cost_method=avg&as_of=2026-12-02#ledger";
  const app = await launch(previous, {}, false, {
    [`GET ${API}/trades?*`]: request => tradePage(request, total),
  });
  await app.waitFor("华泰主账户");
  const before = (await snapshot(app, "before")).writes.length;
  // The browser has a previous entry, then opens this restored out-of-range URL.
  await app.host.send("address", { url: "https://app.invalid/console/portfolio?tab=trades&account_id=1&cost_method=avg&as_of=2026-12-02&page=99#ledger" });
  await app.waitUntil(() => latest(app, "trades") === `${API}/trades?account_id=1&page=${page}&page_size=20`);
  await app.waitFor(total === 0 ? "还没有交易记录" : `共 ${total} 条交易`);
  const normalized = await snapshot(app, "normalized");
  const relative = `/console/portfolio?tab=trades&account_id=1&cost_method=avg&as_of=2026-12-02${page === 1 ? "" : `&page=${page}`}#ledger`;
  expect(normalized.relative).toBe(relative);
  expect(normalized.writes.slice(before)).toEqual([{ url: `https://app.invalid${relative}`, history: "replace" }]);

  // Replace leaves the previous entry immediately behind the normalized URL;
  // delivering that Back move must not return to page=99 or enqueue another push.
  await app.host.send("address", { url: `https://app.invalid${previous}`, reason: "back" });
  const back = await snapshot(app, "back");
  expect(back.relative).toBe(previous);
  expect(app.accessibility("role:tab[持仓与风险]")?.selected).toBe(true);
  expect(back.writes).toEqual(normalized.writes);
});

// Catch a blanket switch to replace that would erase intentional pagination.
test("holdings user Next and Previous push history while preserving deployment base and hash", async () => {
  const app = await launch("/console/portfolio?tab=trades&account_id=1&cost_method=avg&as_of=2026-12-02#ledger", {}, false, {
    [`GET ${API}/trades?*`]: request => tradePage(request, 41),
  });
  await app.waitFor("共 41 条交易");
  const before = (await snapshot(app, "before")).writes.length;
  await app.press("label:下一页");
  await app.waitUntil(() => latest(app, "trades").includes("page=2&"));
  await app.waitFor("第 2 / 3 页");
  const next = await snapshot(app, "next");
  expect(next.relative).toBe("/console/portfolio?tab=trades&account_id=1&cost_method=avg&as_of=2026-12-02&page=2#ledger");
  expect(next.writes.slice(before)).toEqual([{ url: "https://app.invalid/console/portfolio?tab=trades&account_id=1&cost_method=avg&as_of=2026-12-02&page=2#ledger", history: "push" }]);
  await app.press("label:上一页");
  await app.waitUntil(() => latest(app, "trades").includes("page=1&"));
  await app.waitFor("第 1 / 3 页");
  const previous = await snapshot(app, "previous");
  expect(previous.relative).toBe("/console/portfolio?tab=trades&account_id=1&cost_method=avg&as_of=2026-12-02#ledger");
  expect(previous.writes.slice(next.writes.length)).toEqual([{ url: "https://app.invalid/console/portfolio?tab=trades&account_id=1&cost_method=avg&as_of=2026-12-02#ledger", history: "push" }]);
});
