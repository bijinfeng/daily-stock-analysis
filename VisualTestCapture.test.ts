import { expect, test } from "nsh/test";
import { captureVisual } from "./VisualTestCapture";

const unsupported = "a screenshot needs a real platform, which draws the app: run the test with `--target`";

test("capture only downgrades the exact layout-only renderer error", async () => {
  for (const failure of [new Error(unsupported), { message: unsupported }]) {
    const result = await captureVisual({ screenshot: async () => { throw failure; } }, "unused.png");
    expect(result.rendered).toBe(false);
  }
});

test("capture propagates permission and file errors instead of hiding them", async () => {
  for (const message of ["permission denied", "output directory missing", unsupported + " unexpected suffix"]) {
    await expect(captureVisual({ screenshot: async () => { throw new Error(message); } }, "unused.png")).rejects.toThrow(message);
  }
});

test("capture rejects missing PNG signatures even when bytes are large", async () => {
  await expect(captureVisual({ screenshot: async () => new Uint8Array(1200) }, "unused.png")).rejects.toThrow("invalid PNG screenshot");
});

test("capture rejects truncated PNG bytes", async () => {
  const tiny = Uint8Array.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]);
  await expect(captureVisual({ screenshot: async () => tiny }, "unused.png")).rejects.toThrow("invalid PNG screenshot");
});
