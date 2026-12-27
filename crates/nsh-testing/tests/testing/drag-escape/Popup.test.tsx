import { expect, open, test } from "nsh/test";

for (const [focus, focusKey] of [["editor", "f1"], ["input", "f2"]]) {
  for (const key of ["escape", "shift+escape"]) {
    test(`${key} is the drag's until it ends, with the focus on the ${focus}`, async () => {
      const app = await open("./Popup.tsx", { platform: "macos" });
      await app.keyboard.press(focusKey);
      await app.dragAndHold("id:source", { x: 0, y: 80 });
      await app.waitFor("Moving file");
      await app.keyboard.press(key);
      await app.waitFor("drops 0, leaves 1");
      expect(app.shows("Moving file")).toBe(false);
      await app.drop();
      // Nothing else heard it.
      expect(app.shows("popup 0, editor 0, app 0")).toBe(true);
      expect(app.shows("drops 0, leaves 1")).toBe(true);
      // The drag over, each key goes where it went before.
      await app.keyboard.press("shift+escape");
      await app.waitFor("popup 0, editor 0, app 1");
      await app.keyboard.press("escape");
      await app.waitFor(focus === "editor" ? "popup 0, editor 1, app 1" : "popup 1, editor 0, app 1");
    });
  }
}
