import { expect, open, test } from "nsh/test";
import { captureVisual } from "./VisualTestCapture";

for (const colorScheme of ["light", "dark"] as const) {
  test(`shared controls keep semantics and contrast in ${colorScheme}`, async () => {
    const app = await open("./SharedUiFixesFixture.tsx", {
      platform: "macos", width: 960, height: 720, colorScheme,
    });
    await app.waitFor("面板一");
    expect(app.accessibility("role:tab[第一项]")?.role).toBe("tab");
    expect(app.accessibility("role:tab[第一项]")?.selected).toBe(true);
    await app.press("role:tab[第二项]");
    await app.waitFor("面板二");
    await app.keyboard.press("tab");
    await app.keyboard.press("left");
    await app.waitFor("面板一");
    await app.keyboard.press("right");
    await app.waitFor("面板二");
    await app.keyboard.press("enter");
    expect(app.accessibility("role:tab[第二项]")?.selected).toBe(true);
    expect(app.accessibility("label:展开数据源明细")?.role).toBe("button");
    expect(app.accessibility("label:展开数据源明细")?.expanded).toBe(false);
    await app.press("label:展开数据源明细");
    await app.waitFor("数据源明细");
    expect(app.accessibility("label:展开数据源明细")?.expanded).toBe(true);
    await app.press("label:打开共享导航");
    await app.waitFor("导航内容");
    expect(app.accessibility("role:dialog[共享导航]")?.name).toBe("共享导航");
    await app.keyboard.press("escape");
    expect(app.shows("导航内容")).toBe(false);
    expect(app.layout("label:启用危险操作")!.height).toBe(28);
    expect(app.layout("label:禁用危险操作")!.height).toBe(28);
    await captureVisual(app, `screenshots/fixes-2027-01-01/shared/shared-${colorScheme}-960x720.png`);
  });
}

function contrast(a: string, b: string, surface: string) {
  const blend = (hex: string, underneath: string) => {
    const alpha = hex.length >= 9 ? parseInt(hex.slice(7, 9), 16) / 255 : 1;
    return "#" + [1, 3, 5].map((i) => Math.round(parseInt(hex.slice(i, i + 2), 16) * alpha + parseInt(underneath.slice(i, i + 2), 16) * (1 - alpha)).toString(16).padStart(2, "0")).join("");
  };
  const background = blend(b, surface);
  const foreground = blend(a, background);
  const luminance = (hex: string) => {
    const channels = [1, 3, 5].map((i) => parseInt(hex.slice(i, i + 2), 16) / 255).map((v) => v <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4);
    return channels[0] * 0.2126 + channels[1] * 0.7152 + channels[2] * 0.0722;
  };
  const x = luminance(foreground), y = luminance(background);
  return (Math.max(x, y) + 0.05) / (Math.min(x, y) + 0.05);
}
for (const colorScheme of ["light", "dark"] as const) {
  test(`tab label colors follow selection and danger states stay readable ${colorScheme}`, async () => {
    const app = await open("./SharedUiFixesFixture.tsx", { platform: "macos", width: 960, height: 720, colorScheme });
    const selectedColor = app.spanStyle("text:第一项").color;
    const mutedColor = app.spanStyle("text:第二项").color;
    expect(selectedColor).not.toBe(mutedColor);
    await app.press("role:tab[第二项]");
    expect(app.spanStyle("text:第二项").color).toBe(selectedColor);
    expect(app.spanStyle("text:第一项").color).toBe(mutedColor);
    for (const label of ["启用危险操作", "禁用危险操作"]) {
      const foreground = app.spanStyle(`text:${label}`).color;
      const background = app.viewStyle(`label:${label}`)?.backgroundColor;
      console.log("BUTTON_CONTRAST", colorScheme, label, foreground, background, app.viewStyle(`label:${label}`)?.effectiveOpacity);
      expect(background).not.toBe(undefined);
      expect(contrast(foreground, background ?? "#000000", colorScheme === "dark" ? "#11161c" : "#f7f8fa")).toBeGreaterThanOrEqual(4.5);
    }
    expect(app.viewStyle("label:禁用危险操作")?.backgroundColor).not.toBe(app.viewStyle("label:启用危险操作")?.backgroundColor);
  });
}

test("shared controls retain 48pt touch targets", async () => {
  const app = await open("./SharedUiFixesFixture.tsx", { platform: "ios", width: 390, height: 844, colorScheme: "dark" });
  expect(app.layout("label:启用危险操作")!.height).toBe(48);
  expect(app.layout("label:禁用危险操作")!.height).toBe(48);
});
