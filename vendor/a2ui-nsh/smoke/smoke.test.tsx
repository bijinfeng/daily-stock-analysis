import { expect, open, test } from "nsh/test";

test("renders an A2UI 1.0 surface through the vendored renderer", async () => {
  const app = await open("./App.tsx", { width: 1280, height: 800 });
  expect(app.texts()).toContain("贵州茅台 600519");
  expect(app.texts()).toContain("A2UI 1.0 · vendored renderer");
});
