import type { App } from "nsh/test";

const REAL_PLATFORM_ERROR = "a screenshot needs a real platform, which draws the app: run the test with `--target`";
const PNG_SIGNATURE = [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a];
const MIN_PNG_BYTES = 1000;

export type VisualTestCaptureResult = { rendered: true } | { rendered: false };

export async function captureVisual(app: Pick<App, "screenshot">, path: string): Promise<VisualTestCaptureResult> {
  try {
    const bytes = await app.screenshot(path);
    if (bytes.length < MIN_PNG_BYTES || PNG_SIGNATURE.some((byte, index) => bytes[index] !== byte)) {
      throw new Error(`invalid PNG screenshot at ${path}: expected PNG signature and at least ${MIN_PNG_BYTES} bytes`);
    }
    return { rendered: true };
  } catch (error) {
    const message = error instanceof Error ? error.message : (typeof error === "object" && error !== null && "message" in error ? error.message : undefined);
    if (message === REAL_PLATFORM_ERROR) {
      console.log("layout-only: real rendering requires --target");
      return { rendered: false };
    }
    throw error;
  }
}
