import { expect, open, test } from "nsh/test";

for (const colorScheme of ["light", "dark"] as const) {
  test(`uses compact desktop bounds in ${colorScheme}`, async () => {
    const app = await open("./CompactControlsFixture.tsx", {
      platform: "macos",
      width: 960,
      height: 720,
      colorScheme,
    });
    for (const measurement of [
      "button-md:28",
      "button-sm:28",
      "button-xs:24",
      "input-md:28",
      "select-md:28",
      "numberinput-md:28",
    ]) {
      await app.waitFor(`text:${measurement}`);
      expect(app.texts()).toContain(measurement);
    }
  });
}
