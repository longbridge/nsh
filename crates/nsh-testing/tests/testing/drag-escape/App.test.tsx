import { expect, open, test } from "nsh/test";

for (const platform of ["windows", "linux", "macos"] as const) {
  for (const key of ["escape", "shift+escape", "ctrl+escape", "alt+escape", "cmd+escape", "ctrl+shift+escape"]) {
    test(`${key} cancels a drag on ${platform}`, async () => {
      const app = await open("./App.tsx", { platform });
      await app.dragAndHold("id:source", { x: 0, y: 80 });
      await app.waitFor("over");
      await app.keyboard.press(key);
      await app.waitFor("left");
      await app.drop();
      expect(app.shows("left")).toBe(true);
      // The next drag is a new one.
      await app.drag("id:source", { x: 0, y: 80 });
      await app.waitFor("dropped");
    });
  }
}
