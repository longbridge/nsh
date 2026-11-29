import { expect, open, test } from "nsh/test";

for (const platform of ["ios", "android", "macos", "linux", "windows", "web"] as const) {
  for (const trigger of ["View trigger", "More actions"]) {
    for (const key of ["enter", "return", "space"]) {
      test(`${key} chooses the focused item of a menu pressed open (${trigger}) on ${platform}`, async () => {
        const app = await open("./App.tsx", { platform });
        await app.press(trigger);
        await app.waitFor("Duplicate");
        await app.keyboard.press("down");
        await app.keyboard.press("down");
        await app.keyboard.press(key);
        await app.waitFor("Last action: Duplicate");
        expect(app.shows("Rename")).toBe(false);
      });
    }
  }
}
