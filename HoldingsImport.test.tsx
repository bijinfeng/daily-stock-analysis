import { expect, test, open, type App, type StubResponse } from "nsh/test";
import { routes } from "./PortfolioSignalUiFixes.support";
import { SERVER_BASE_KEY } from "./src/server-config";

const API = "http://127.0.0.1:8000";
const CSV = "date,symbol,side,quantity,price\n2026-12-01,600519,buy,100,1600";
const parsed = {
  broker: "huatai", record_count: 1, skipped_count: 0, error_count: 0,
  records: [{ trade_date: "2026-12-01", symbol: "600519", side: "buy", quantity: 100,
    price: 1600, fee: 5, tax: 0, trade_uid: null, dedup_hash: "synthetic-1", currency: "CNY" }],
  errors: [],
};

async function launch(overrides: Record<string, StubResponse> = {}) {
  const app = await open("./App.tsx", {
    platform: "macos", width: 1280, height: 820, clock: {},
    storage: { [SERVER_BASE_KEY]: API },
    network: {
      ...routes,
      [`POST ${API}/api/v1/portfolio/imports/csv/parse-json`]: { body: parsed },
      [`POST ${API}/api/v1/portfolio/imports/csv/commit-json`]: { body: {
        account_id: 1, record_count: 1, inserted_count: 1, duplicate_count: 0,
        failed_count: 0, dry_run: false, errors: [],
      } },
      ...overrides,
    },
  });
  await app.press("label:真实持仓");
  await app.waitFor("华泰主账户");
  await app.press("role:tab[CSV 导入]");
  await app.press("label:CSV 券商");
  await app.press("华泰证券");
  return app;
}

async function preview(app: App, account = true) {
  if (account) {
    await app.press("label:CSV 导入账户");
    await app.press("华泰主账户");
  }
  await app.type("label:CSV 内容", CSV);
  await app.press("label:解析 CSV");
  await app.waitFor("解析完成：1 条记录");
}

const commits = (app: App) => app.requests().filter((request) => request.method === "POST" && request.url.endsWith("/commit-json"));
const parses = (app: App) => app.requests().filter((request) => request.method === "POST" && request.url.endsWith("/parse-json"));

async function chooseFormat(app: App, label: string) {
  await app.press("label:导入格式");
  await app.press(label);
}

test("holdings import picks and commits XLSX as unchanged binary bytes and omits automatic broker", async () => {
  const app = await launch({
    [`POST ${API}/api/v1/portfolio/imports/xlsx/parse-json`]: { body: parsed },
    [`POST ${API}/api/v1/portfolio/imports/xlsx/commit-json`]: { body: {
      account_id: 1, record_count: 1, inserted_count: 1, duplicate_count: 0,
      failed_count: 0, dry_run: false, errors: [],
    } },
  });
  await chooseFormat(app, "XLSX");
  expect(app.shows("label:XLSX 内容")).toBe(false);
  app.onPick(() => [{ name: "trades.xlsx", type: "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet", data: new Uint8Array([0x50, 0x4b, 0x03, 0x04, 0xff, 0x80, 0]) }]);
  await app.press("label:选择交易文件");
  await app.waitFor("trades.xlsx");
  expect(app.picks()[0]!.maxSize).toBe(1048576);
  expect(app.picks()[0]!.multiple).toBe(false);
  // All replacement drops must reach application validation, even unsupported extensions.
  expect(app.picks()[0]!.filters).toEqual([]);
  await app.press("label:解析 XLSX");
  await app.waitFor("解析完成：1 条记录");
  const body = JSON.parse(parses(app)[0]!.body!);
  expect(body.content_base64).toBe("UEsDBP+AAA==");
  expect(body.broker).toBe(undefined);
  await app.press("label:XLSX 导入账户");
  await app.press("华泰主账户");
  await app.press("label:导入 XLSX 到账户");
  expect(commits(app).length).toBe(0);
  await app.press("label:确认导入交易");
  await app.waitFor("导入完成");
  const commitBody = JSON.parse(commits(app)[0]!.body!);
  expect(commitBody.content_base64).toBe("UEsDBP+AAA==");
  expect(commitBody.broker).toBe(undefined);
  expect(commitBody.account_id).toBe(1);
});

for (const fixture of [
  { format: "flex", label: "Flex" },
  { format: "text", label: "文本" },
]) {
  test(`holdings import accepts Excel CSV MIME in ${fixture.format} with original bytes`, async () => {
    const app = await launch({ [`POST ${API}/api/v1/portfolio/imports/${fixture.format}/parse-json`]: { body: parsed } });
    await chooseFormat(app, fixture.label);
    app.onPick(() => [{ name: "trades.csv", type: "application/vnd.ms-excel", data: new Uint8Array([0xef, 0xbb, 0xbf, 0x61, 0x0d, 0x0a]) }]);
    await app.press("label:选择交易文件");
    expect(app.shows("trades.csv")).toBe(true);
    await app.press(`label:解析 ${fixture.label}`);
    await app.waitFor(`label:${fixture.label} 解析结果`);
    expect(parses(app).length).toBe(1);
    const body = JSON.parse(parses(app)[0]!.body!);
    expect(body.content_base64).toBe("77u/YQ0K");
    expect(body.broker).toBe(undefined);
  });
}

for (const fixture of [
  { name: "empty.csv", type: "text/csv", data: new Uint8Array(), message: "文件为空" },
  { name: "wrong.xlsx", type: "application/octet-stream", data: new Uint8Array([1]), message: "文件类型不匹配" },
  { name: "wrong.csv", type: "image/png", data: new Uint8Array([1]), message: "文件类型不匹配" },
  { name: "large.csv", type: "text/csv", data: new Uint8Array(1048577), message: "文件超过 1 MiB" },
]) {
  test(`holdings import rejects invalid file ${fixture.name} ${fixture.type} before parsing`, async () => {
    const app = await launch();
    app.onPick(() => [fixture]);
    await app.press("label:选择交易文件");
    expect(app.texts().some((text) => text.startsWith(fixture.message))).toBe(true);
    await app.press("label:解析 CSV");
    expect(parses(app).length).toBe(0);
  });
}

test("holdings import explains URI-only desktop drops without reading local files", async () => {
  const app = await launch();
  await app.dropFiles("label:选择交易文件", ["file:///synthetic/trades.csv"]);
  await app.waitFor("此拖入仅提供文件路径，请点击选择交易文件");
  expect(parses(app).length).toBe(0);
});

test("holdings import unsupported replacement drop clears preview and offers picker recovery", async () => {
  const app = await launch();
  await preview(app);
  await app.dropFiles("label:选择交易文件", ["file:///synthetic/replacement.png"]);
  expect(app.shows("label:CSV 解析结果")).toBe(false);
  expect(app.enabled("label:导入 CSV 到账户")).toBe(false);
  await app.waitFor("此拖入仅提供文件路径，请点击选择交易文件");
  expect(commits(app).length).toBe(0);
  await app.press("label:解析 CSV");
  expect(parses(app).length).toBe(1);
  app.onPick(() => [{ name: "recovery.csv", type: "text/csv", data: new TextEncoder().encode(CSV) }]);
  await app.press("label:选择交易文件");
  await app.press("label:解析 CSV");
  await app.waitFor("label:CSV 解析结果");
  expect(app.enabled("label:导入 CSV 到账户")).toBe(true);
});

test("holdings import rejects pasted UTF-8 content over the byte limit", async () => {
  const app = await launch();
  // 349,526 three-byte characters: 1,048,578 bytes, despite fewer than 1 MiB characters.
  await app.paste("label:CSV 内容", { text: "交".repeat(349526) });
  await app.press("label:解析 CSV");
  await app.waitFor("内容超过 1 MiB，请缩小内容后重试");
  expect(parses(app).length).toBe(0);
  expect(app.shows("label:CSV 解析结果")).toBe(false);
});

test("holdings import picker cancellation preserves preview and pasted input replaces selected bytes", async () => {
  const app = await launch();
  await preview(app);
  app.onPick(() => null);
  await app.press("label:选择交易文件");
  expect(app.shows("label:CSV 解析结果")).toBe(true);
  expect(app.enabled("label:导入 CSV 到账户")).toBe(true);
  expect(commits(app).length).toBe(0);
  app.onPick(() => [{ name: "trades.csv", type: "text/csv", data: new TextEncoder().encode(CSV) }]);
  await app.press("label:选择交易文件");
  expect(app.shows("label:CSV 解析结果")).toBe(false);
  await app.waitFor("trades.csv");
  await app.type("label:CSV 内容", "replacement");
  expect(app.shows("trades.csv")).toBe(false);
  await app.press("label:解析 CSV");
  await app.waitFor("label:CSV 解析结果");
  expect(JSON.parse(parses(app)[1]!.body!).content_base64).toBe("cmVwbGFjZW1lbnQ=");
});

test("holdings import format and broker changes clear stale content and preview", async () => {
  const app = await launch({ [`GET ${API}/api/v1/portfolio/imports/csv/brokers`]: { body: { brokers: [
    { broker: "huatai", display_name: "华泰证券", aliases: [] },
    { broker: "citic", display_name: "中信证券", aliases: [] },
  ] } } });
  await preview(app);
  await app.press("label:CSV 券商");
  await app.press("中信证券");
  expect(app.shows("label:CSV 解析结果")).toBe(false);
  await app.press("label:解析 CSV");
  await app.waitFor("label:CSV 解析结果");
  await chooseFormat(app, "文本");
  expect(app.shows("label:CSV 解析结果")).toBe(false);
  await app.press("label:解析 文本");
  expect(parses(app).length).toBe(2);
  await app.waitFor("请粘贴 文本 内容或选择文件");
});

test("holdings import never offers unavailable OCR or unknown formats", async () => {
  const app = await launch({ [`GET ${API}/api/v1/portfolio/imports/formats`]: { body: { formats: [
    { format: "image", available: false, description: "OCR" },
    { format: "unknown", available: true },
    { format: "constructor", available: true },
    { format: "xlsx", available: false },
    { format: "text", available: true },
  ] } } });
  await app.press("label:导入格式");
  expect(app.shows("IMAGE")).toBe(false);
  expect(app.shows("UNKNOWN")).toBe(false);
  expect(app.shows("CONSTRUCTOR")).toBe(false);
  expect(app.shows("XLSX")).toBe(false);
  expect(app.shows("文本")).toBe(true);
});

test("holdings import requires a valid active account and nonempty parsed records", async () => {
  const app = await launch();
  await preview(app, false);
  await app.press("label:导入 CSV 到账户");
  await app.waitFor("请选择要导入的有效账户");
  expect(commits(app).length).toBe(0);
  expect(app.shows("确认导入交易？")).toBe(false);
});

test("holdings import discloses parse errors, missing details and skipped rows", async () => {
  const app = await launch({ [`POST ${API}/api/v1/portfolio/imports/csv/parse-json`]: { body: {
    ...parsed, record_count: 0, records: [], error_count: 25, skipped_count: 3,
    errors: ["row 2: synthetic bad date", "row 5: synthetic bad side"],
  } } });
  await app.type("label:CSV 内容", CSV);
  await app.press("label:解析 CSV");
  await app.waitFor("row 2: synthetic bad date");
  expect(app.shows("row 5: synthetic bad side")).toBe(true);
  expect(app.shows("仅返回 2 条错误详情，共 25 条错误")).toBe(true);
  expect(app.shows("后端未提供跳过记录的逐行详情")).toBe(true);
  expect(app.enabled("label:导入 CSV 到账户")).toBe(false);
  expect(app.shows("确认导入交易？")).toBe(false);
  expect(commits(app).length).toBe(0);
});

for (const phase of ["parse", "commit"]) {
  test(`holdings import surfaces ${phase} request failure without success feedback`, async () => {
    const app = await launch({ [`POST ${API}/api/v1/portfolio/imports/csv/${phase}-json`]: { status: 422, body: { message: `synthetic ${phase} failure` } } });
    if (phase === "parse") {
      await app.type("label:CSV 内容", CSV);
      await app.press("label:解析 CSV");
    } else {
      await preview(app);
      await app.press("label:导入 CSV 到账户");
      await app.press("label:确认导入交易");
    }
    await app.waitFor(`synthetic ${phase} failure`);
    expect(app.shows("导入完成")).toBe(false);
  });
}

test("holdings import keeps controls locked during delayed parse and submits only once", async () => {
  const app = await launch({
    [`POST ${API}/api/v1/portfolio/imports/csv/parse-json`]: { body: parsed, delay: 10000 },
    [`POST ${API}/api/v1/portfolio/imports/csv/commit-json`]: { body: {
      account_id: 1, record_count: 1, inserted_count: 1, duplicate_count: 0,
      failed_count: 0, dry_run: false, errors: [],
    }, delay: 10000 },
  });
  await app.press("label:CSV 导入账户");
  await app.press("华泰主账户");
  await app.type("label:CSV 内容", CSV);
  await app.press("label:解析 CSV");
  expect(parses(app).length).toBe(1);
  expect(app.enabled("label:导入格式")).toBe(false);
  expect(app.enabled("label:CSV 券商")).toBe(false);
  expect(app.enabled("label:CSV 内容")).toBe(false);
  expect(app.enabled("label:清空导入")).toBe(false);
  expect(app.enabled("label:CSV 导入账户")).toBe(false);
  expect(app.enabled("label:选择交易文件")).toBe(false);
  await app.wait(10000);
  await app.waitFor("label:CSV 解析结果");
  await app.press("label:导入 CSV 到账户");
  await app.press("label:确认导入交易");
  expect(commits(app).length).toBe(1);
  expect(app.enabled("label:导入 CSV 到账户")).toBe(false);
  expect(app.enabled("label:CSV 内容")).toBe(false);
  await app.wait(10000);
  await app.waitFor("导入完成");
  expect(app.enabled("label:导入 CSV 到账户")).toBe(false);
  expect(commits(app).length).toBe(1);
  await app.type("label:CSV 内容", "new content");
  expect(app.shows("导入完成")).toBe(false);
  expect(app.shows("label:CSV 解析结果")).toBe(false);
});

test("holdings import displays complete failure counts and bounded original commit details", async () => {
  const app = await launch({ [`POST ${API}/api/v1/portfolio/imports/csv/commit-json`]: { body: {
    account_id: 1, record_count: 25, inserted_count: 0, duplicate_count: 0,
    failed_count: 25, dry_run: false, errors: ["idx=0: synthetic rejected trade", "idx=24: synthetic missing symbol"],
  } } });
  await preview(app);
  await app.press("label:导入 CSV 到账户");
  await app.press("label:确认导入交易");
  await app.waitFor("新增 0 条，重复 0 条，失败 25 条");
  expect(app.shows("导入存在失败")).toBe(true);
  expect(app.shows("导入完成")).toBe(false);
  expect(app.shows("idx=0: synthetic rejected trade")).toBe(true);
  expect(app.shows("idx=24: synthetic missing symbol")).toBe(true);
  expect(app.shows("仅返回 2 条失败详情，共 25 条失败")).toBe(true);
});

test("holdings import parses and commits explicit text broker and UTF-8 bytes without generic mapping", async () => {
  const app = await launch({
    [`GET ${API}/api/v1/portfolio/imports/formats`]: { body: { formats: [
      { format: "text", available: true, brokers: ["generic", "huatai"] },
    ] } },
    [`POST ${API}/api/v1/portfolio/imports/text/parse-json`]: { body: parsed },
    [`POST ${API}/api/v1/portfolio/imports/text/commit-json`]: { body: {
      account_id: 1, record_count: 1, inserted_count: 1, duplicate_count: 0,
      failed_count: 0, dry_run: false, errors: [],
    } },
  });
  await chooseFormat(app, "文本");
  await app.press("label:文本 券商");
  expect(app.shows("generic")).toBe(false);
  await app.press("华泰证券");
  await app.type("label:文本 内容", "交易");
  await app.press("label:解析 文本");
  await app.waitFor("label:文本 解析结果");
  const body = JSON.parse(parses(app)[0]!.body!);
  expect(body.broker).toBe("huatai");
  expect(body.content_base64).toBe("5Lqk5piT");
  await app.press("label:文本 导入账户");
  await app.press("华泰主账户");
  await app.press("label:导入 文本 到账户");
  expect(commits(app).length).toBe(0);
  await app.press("label:确认导入交易");
  await app.waitFor("导入完成");
  const commitBody = JSON.parse(commits(app)[0]!.body!);
  expect(commitBody.broker).toBe("huatai");
  expect(commitBody.content_base64).toBe("5Lqk5piT");
  expect(commitBody.account_id).toBe(1);
});

test("holdings import preview retains duplicate records returned by the parser", async () => {
  const app = await launch({ [`POST ${API}/api/v1/portfolio/imports/csv/parse-json`]: { body: {
    ...parsed, record_count: 2, records: [parsed.records[0], parsed.records[0]],
  } } });
  await app.type("label:CSV 内容", CSV);
  await app.press("label:解析 CSV");
  await app.waitFor("label:CSV 解析结果");
  expect(app.texts("label:CSV 解析结果").join(" ").split("600519").length - 1).toBe(2);
});

test("holdings import requires confirmation before any ledger write and cancellation is safe", async () => {
  const app = await launch();
  await preview(app);
  await app.press("label:导入 CSV 到账户");
  expect(commits(app).length).toBe(0);
  await app.waitFor("确认导入交易？");
  await app.press("label:取消导入交易");
  expect(commits(app).length).toBe(0);
  await app.press("label:导入 CSV 到账户");
  await app.press("label:确认导入交易");
  await app.waitFor("导入完成");
  expect(commits(app).length).toBe(1);
  const body = JSON.parse(commits(app)[0]!.body!);
  expect(body.account_id).toBe(1);
  expect(body.dry_run).toBe(false);
  expect(body.broker).toBe("huatai");
  expect(body.content_base64).toBe(btoa(CSV));
});

test("holdings import invalidates the old preview when the input is edited", async () => {
  const app = await launch();
  await preview(app);
  expect(app.shows("label:CSV 解析结果")).toBe(true);
  await app.type("label:CSV 内容", "\n2026-12-02,000001,buy,1,10");
  expect(app.shows("label:CSV 解析结果")).toBe(false);
  expect(commits(app).length).toBe(0);
});

test("holdings import exposes every commit row error instead of a success-only summary", async () => {
  const app = await launch({
    [`POST ${API}/api/v1/portfolio/imports/csv/commit-json`]: { body: {
      account_id: 1, record_count: 3, inserted_count: 1, duplicate_count: 1,
      failed_count: 1, dry_run: false, errors: ["row 4: synthetic invalid quantity", "row 7: synthetic missing symbol"],
    } },
  });
  await preview(app);
  await app.press("label:导入 CSV 到账户");
  await app.press("label:确认导入交易");
  await app.waitFor("新增 1 条，重复 1 条，失败 1 条");
  expect(app.shows("row 4: synthetic invalid quantity")).toBe(true);
  expect(app.shows("row 7: synthetic missing symbol")).toBe(true);
});
