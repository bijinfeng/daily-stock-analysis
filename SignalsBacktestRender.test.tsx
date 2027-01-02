import { expect, test } from "nsh/test";
import { captureVisual } from "./VisualTestCapture";
import { launch, listRequests, resultRequests } from "./SignalsBacktestUrl.support";

function horizontalFit(frame: { x: number; width: number } | null, width: number) {
  return !!frame && frame.width > 0 && frame.x >= -1 && frame.x + frame.width <= width + 1;
}

// Run this file with --target macos --headless for rendered evidence. The ordinary
// full suite still checks layout; its explicit layout-only result is not a PNG.
for (const colorScheme of ["light", "dark"] as const) {
  for (const width of [375, 960]) {
    test(`signals rendered compact filters detail and create ${colorScheme} ${width}`, async () => {
      const app = await launch("/console/signals?status=active&market=cn", { width, height: 640, colorScheme, clock: {} });
      await app.waitFor("贵州茅台");
      expect(listRequests(app).some(r => r.url.includes("status=active"))).toBe(true);
      for (const label of ["按市场筛选", "按操作筛选", "按状态筛选", "按来源筛选", "按股票代码筛选"]) {
        expect(horizontalFit(app.layout(`label:${label}`), width)).toBe(true);
      }
      await app.scroll("label:按股票代码筛选", 420);
      console.log("RENDER", colorScheme, width, "signals-filters", JSON.stringify(await captureVisual(app, `/tmp/dsa-signals-backtest-signals-filters-${colorScheme}-${width}.png`)));
      await app.type("label:按股票代码筛选", "600519");
      expect(listRequests(app).some(r => r.url.includes("stock_code=600519"))).toBe(false);
      const applyFocused = () => app.viewStyle("label:应用筛选")?.boxShadow?.some(layer => layer.spread > 0) ?? false;
      for (let i = 0; i < 50 && !applyFocused(); i += 1) await app.keyboard.press("tab");
      expect(applyFocused()).toBe(true);
      console.log("RENDER", colorScheme, width, "signals-keyboard-focus", JSON.stringify(await captureVisual(app, `/tmp/dsa-signals-backtest-signals-focus-${colorScheme}-${width}.png`)));
      await app.keyboard.press("enter");
      expect(listRequests(app)[listRequests(app).length - 1].url).toContain("stock_code=600519");
      await app.press("label:查看 600519 信号详情");
      await app.waitFor("label:决策信号详情");
      expect(horizontalFit(app.layout("label:决策信号详情"), width)).toBe(true);
      console.log("RENDER", colorScheme, width, "signals-detail", JSON.stringify(await captureVisual(app, `/tmp/dsa-signals-backtest-signals-detail-${colorScheme}-${width}.png`)));
      await app.keyboard.press("escape");
      await app.waitFor("label:决策信号详情", { state: "gone" });
      await app.press("label:新建决策信号");
      await app.waitFor("label:新建决策信号对话框");
      expect(horizontalFit(app.layout("label:新建决策信号对话框"), width)).toBe(true);
      console.log("RENDER", colorScheme, width, "signals-create", JSON.stringify(await captureVisual(app, `/tmp/dsa-signals-backtest-signals-create-${colorScheme}-${width}.png`)));
      const submit = app.layout("label:提交新建信号");
      expect(!!submit && !submit.clipped && submit.y >= 0 && submit.y + submit.height <= 640).toBe(true);
      await app.scroll("label:新建信号表单", 1000);
      const reason = app.layout("label:信号理由");
      expect(!!reason && !reason.clipped && reason.y >= 0 && reason.y + reason.height <= 640).toBe(true);
      console.log("RENDER", colorScheme, width, "signals-create-footer", JSON.stringify(await captureVisual(app, `/tmp/dsa-signals-backtest-signals-create-footer-${colorScheme}-${width}.png`)));
      await app.keyboard.press("escape");
      await app.waitFor("label:新建决策信号对话框", { state: "gone" });
    });
    test(`backtest rendered applied dates and contained table ${colorScheme} ${width}`, async () => {
      const app = await launch("/console/backtest?tab=evaluation&code=600519&window=10&from=2026-12-01&to=2026-12-31", { width, height: 640, colorScheme });
      await app.waitFor("贵州茅台");
      expect(resultRequests(app).some(r => r.url.includes("analysis_date_from=2026-12-01"))).toBe(true);
      if (width === 375) {
        // Six CJK characters at the incumbent 12px label size must remain
        // readable, rather than shrinking every stock metric into one row.
        expect(app.layout("label:个股绩效汇总 >> text:平均模拟收益")?.width ?? 0).toBeGreaterThanOrEqual(72);
      }
      for (const label of ["筛选代码", "后验开始日期", "后验结束日期", "后验横向滚动"]) {
        expect(horizontalFit(app.layout(`label:${label}`), width)).toBe(true);
      }
      await app.scroll("label:回测页面滚动", width === 375 ? 1050 : 500);
      console.log("RENDER", colorScheme, width, "backtest-filters", JSON.stringify(await captureVisual(app, `/tmp/dsa-signals-backtest-backtest-filters-${colorScheme}-${width}.png`)));
      // Native font metrics can overflow at 960px while layout-only metrics fit.
      // Scroll only when the detail control actually extends beyond the viewport.
      if (!horizontalFit(app.layout("label:展开后验明细 101"), width)) {
        await app.scroll("label:后验横向滚动", 700);
      }
      expect(horizontalFit(app.layout("label:展开后验明细 101"), width)).toBe(true);
      await app.press("label:展开后验明细 101");
      await app.waitFor("方向判断");
      if (width === 375) {
        expect(app.layout("label:后验明细 >> text:10 个交易日")?.width ?? 0).toBeGreaterThanOrEqual(160);
        expect(app.layout("label:后验明细 >> text:首次触及")?.width ?? 0).toBeGreaterThanOrEqual(180);
      }
      expect(app.accessibility("label:收起后验明细 101")?.expanded).toBe(true);
      await app.scroll("label:回测页面滚动", 1000);
      const direction = app.layout("方向判断");
      expect(!!direction && !direction.clipped && direction.y >= 0 && direction.y + direction.height <= 640).toBe(true);
      console.log("RENDER", colorScheme, width, "backtest-detail", JSON.stringify(await captureVisual(app, `/tmp/dsa-signals-backtest-backtest-detail-${colorScheme}-${width}.png`)));
      await app.press("label:收起后验明细 101");
      expect(app.accessibility("label:展开后验明细 101")?.expanded).toBe(false);
    });
  }
}
