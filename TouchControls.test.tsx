import { expect, open, test, type App, type LayoutTreeNode } from "nsh/test";

function descendants(nodes: LayoutTreeNode[]): LayoutTreeNode[] {
  return nodes.flatMap((node) => [node, ...descendants(node.children)]);
}

// A pointerEvents:none probe forces routed_press through hit_pointer_for.
// Directly pressing a control can bypass a miss on its ancestor, so it is
// deliberately NOT used as evidence of expanded target geometry.
async function tap(app: App, x: number, y: number) {
  const probe = app.layout("id:coordinate-probe")!;
  await app.press("id:coordinate-probe", { position: { x: x - probe.x, y: y - probe.y } });
}

for (const platform of ["ios", "android"] as const) {
  for (const size of ["default", "md", "sm", "xs"] as const) {
    test("headless simulation " + platform + "/" + size + ": 48pt frames, hit targets and local interactions", async () => {
      const app = await open("./TouchControlsFixture.tsx", { platform, width: 390, height: 844, keyboardHeight: 200, host: { params: { size } } });
      await app.waitFor("text:platform:" + platform + ":phone:false");
      for (const id of ["button", "input", "select-trigger", "number"]) {
        const frame = app.layout("id:" + id)!;
        expect(frame.height).toBe(48);
        expect(frame.hidden).toBe(false);
        expect(frame.clipped).toBe(false);
      }
      const root = descendants(app.layoutTree()).find((node) => node.testID === "number")!;
      console.log(platform + "/" + size + " frames", JSON.stringify({ button: app.layout("id:button"), input: app.layout("id:input"), select: app.layout("id:select-trigger"), number: root.frame, parts: root.children.map(({ type, frame }) => ({ type, frame })) }));
      const button = app.layout("id:button")!;
      let presses = 0;
      let misses = 0;
      for (const dy of [-23.75, 23.75]) {
        await tap(app, button.x + button.width / 2, button.y + button.height / 2 + dy);
        expect(app.texts()).toContain("presses:" + ++presses);
      }
      // Negative control proves the probe routes misses to the background.
      for (const dy of [-24.25, 24.25]) {
        await tap(app, button.x + button.width / 2, button.y + button.height / 2 + dy);
        expect(app.texts()).toContain("presses:" + presses);
        expect(app.texts()).toContain("misses:" + ++misses);
      }
      // These are interaction evidence only, NOT native coordinate-hit evidence.
      await app.clear("id:input");
      expect(app.texts()).toContain("focus:input");
      await app.clear("id:input");
      await app.type("id:input", "edited");
      expect(app.value("id:input")).toBe("edited");
      await app.clear("label:Touch number");
      expect(app.texts()).toContain("focus:number");
      expect(app.texts()).toContain("blurs:1");
      await app.clear("label:Touch number");
      await app.type("label:Touch number", "12");
      expect(app.value("label:Touch number")).toBe("12");
      const steps = root.children.filter((node) => node.type === "view" && node.frame.width > 0 && node.children.some((child) => child.type === "canvas"));
      expect(steps.map((step) => [step.frame.width, step.frame.height])).toEqual([[48, 48], [48, 48]]);
      let number = 12;
      for (const [index, step] of steps.entries()) {
        const delta = index === 0 ? -1 : 1;
        const { x, y, width, height } = step.frame;
        const points = [
          [x + 0.75, y + 0.75],
          [x + width - 0.75, y + 0.75],
          [x + 0.75, y + height - 0.75],
          [x + width - 0.75, y + height - 0.75],
          [x + width / 2, y + 0.75],
          [x + width / 2, y + height - 0.75],
          [x + 0.75, y + height / 2],
          [x + width - 0.75, y + height / 2],
        ];
        for (const [px, py] of points) {
          await tap(app, px, py);
          number += delta;
          expect(app.value("label:Touch number")).toBe(String(number));
        }
      }
      expect(number).toBe(12);
      const select = app.layout("id:select-trigger")!;
      for (const [index, dy] of [-23.75, 23.75].entries()) {
        await tap(app, select.x + select.width / 2, select.y + select.height / 2 + dy);
        await app.waitFor("text:Option two");
        expect(app.texts()).toContain("expanded:true");
        if (index === 0) {
          await app.press("text:Option two");
          await app.waitFor("text:expanded:false");
          expect(app.texts()).toContain("selected:two");
        } else {
          await app.back();
          await app.waitFor("text:expanded:false");
          expect(app.texts()).toContain("selected:two");
        }
      }
      expect(app.requests()).toEqual([]);
      console.log(platform + "/" + size + " button font", app.spanStyle("text:Touch action").fontSize);
    });
  }
}

// Native field coordinate focus is unsupported by this headless Press driver.
// Do not turn that driver limitation into a passing or expected-failure target
// assertion: the exact Input/NumberInput native hit bounds remain unverified.
