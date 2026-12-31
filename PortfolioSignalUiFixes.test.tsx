import { captureVisual } from "./VisualTestCapture";
import { expect, test, type App } from "nsh/test";
import { launch, routes, portfolioRisk } from "./PortfolioSignalUiFixes.support";
const DIR = "screenshots/fixes-2027-01-01/portfolio-signal";
function visible(app: App, selector: string, width: number, height: number) {
  const f = app.layout(selector);
  return !!f && !f.clipped && !f.hidden && f.width > 0 && f.height > 0 && f.x >= 0 && f.y >= 0 && f.x + f.width <= width && f.y + f.height <= height;
}
for (const scheme of ["light", "dark"] as const) {
  test(`holdings horizontal recovery ${scheme}`, async () => {
    const app = await launch("真实持仓", scheme, 1050, 640);
    await app.waitFor("192,800.00");
    await app.scroll("label:持仓页面滚动", 260);
    const before = app.layout("label:分析持仓 600519");
    expect(visible(app, "label:分析持仓 600519", 1050, 640)).toBe(false);
    await app.scroll("label:持仓横向滚动", 96);
    const after = app.layout("label:分析持仓 600519");
    console.log("HORIZONTAL", scheme, JSON.stringify({ before, after }));
    expect((after?.x ?? 0) < (before?.x ?? 0)).toBe(true);
    expect(visible(app, "label:分析持仓 600519", 1050, 640)).toBe(true);
    await captureVisual(app, `${DIR}/holdings-recovered-${scheme}-1050.png`);
    await app.press("label:分析持仓 600519");
    expect(app.requests().filter(r => r.method === "POST" && r.url.endsWith("/analysis")).length).toBe(1);
  });
  for (const width of [1280, 960]) {
    test(`signal complete price ${scheme} ${width}`, async () => {
      const height = width === 1280 ? 820 : 640;
      const app = await launch("决策信号", scheme, width, height);
      await app.waitFor("贵州茅台");
      await app.press("label:查看 600519 信号详情");
      await app.waitFor("后验结果");
      const price = "label:信号详情入场区间";
      // Native initial focus may reveal the lower feedback controls. Verify
      // the price through the Sheet's real vertical reading path, not by
      // treating offscreen scroll content as horizontal text truncation.
      if (!visible(app, price, width, height)) await app.scroll(price, -10000);
      console.log("ENTRY", JSON.stringify(app.layout(price)));
      expect(visible(app, price, width, height)).toBe(true);
      expect(app.layout(price)?.width ?? 0).toBeGreaterThanOrEqual(170);
      for (const action of ["标记已结束", "标记已失效", "归档"]) console.log("FOOTER", scheme, width, action, JSON.stringify(app.layout(`label:${action}`)));
      await captureVisual(app, `${DIR}/signal-detail-${scheme}-${width}.png`);
    });
  }
  test(`equity currency slot ${scheme}`, async () => {
    const app = await launch("真实持仓", scheme, 1050, 640);
    await app.waitFor("192,800.00");
    expect(visible(app, "label:总权益币种", 1050, 640)).toBe(true);
    expect(visible(app, "label:总权益金额", 1050, 640)).toBe(true);
    await captureVisual(app, `${DIR}/equity-${scheme}-1050.png`);
  });
}
for (const state of ["normal", "near", "breach"] as const) {
  test(`stop loss ${state}`, async () => {
    routes["GET http://127.0.0.1:8000/api/v1/portfolio/risk?cost_method=fifo"] = { body: { ...portfolioRisk, stop_loss: { triggered: state === "breach", alert_pct: 8, items: state === "normal" ? [] : [{ symbol: "600519", status: state, drawdown_pct: state === "breach" ? 9 : 7 }] } } };
    const app = await launch("真实持仓", "light", 1050, 640);
    await app.waitFor("192,800.00");
    expect(app.shows(state === "normal" ? "0 项正常" : state === "near" ? "1 项接近阈值" : "1 项已触发")).toBe(true);
  });
}

for (const branch of ["trades", "posterior"]) {
  test(`backtest horizontal ${branch}`, async () => {
    const app = await launch("历史回测", "light", 1050, 640);
    await app.waitFor("尚未运行参数回测");
    if (branch === "trades") {
      await app.press("label:获取行情");
      await app.waitFor("行情已就绪");
      await app.press("label:运行参数回测");
      await app.waitFor("回测结果");
      await app.scroll("label:回测页面滚动", 900);
    } else {
      await app.press("role:tab[建议后验]");
      await app.waitFor("贵州茅台");
      await app.scroll("label:回测页面滚动", 400);
    }
    if (branch === "trades") await app.scroll("label:回测交易横向滚动", 68);
    console.log("BACKTEST", branch, JSON.stringify(app.layout(branch === "trades" ? "text:离场原因" : "label:展开后验明细 101")));
    expect(visible(app, branch === "trades" ? "text:离场原因" : "label:展开后验明细 101", 1050, 640)).toBe(true);
    if (branch === "posterior") { await app.press("label:展开后验明细 101"); await app.waitFor("方向判断"); }
    await captureVisual(app, `${DIR}/backtest-${branch}.png`);
  });
}
