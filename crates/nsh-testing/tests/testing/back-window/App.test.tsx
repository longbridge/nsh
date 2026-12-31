import { expect, open, test } from "nsh/test";

// On the desktops, going back acts in the window with the keyboard focus,
// the one pressed in last, whether a back listener passes the press on or
// none listens.
for (const platform of ["macos", "windows", "linux"] as const) {
  for (const armed of [false, true]) {
    const how = armed ? "a listener passing it on" : "no listener";

    test(`back with ${how} goes back only in the window pressed last on ${platform}`, async () => {
      const app = await open("./MainWindow.tsx", { platform });
      await app.press("id:main-push");
      await app.press("id:main-open-second");
      await app.waitFor("second home");
      await app.press("id:second-push");
      await app.waitFor("second detail");
      if (armed) await app.press("id:second-arm-false");

      await app.back();
      await app.waitFor("second detail", { state: "gone" });
      expect(app.shows("second home")).toBe(true);
      expect(app.shows("main detail")).toBe(true);
      if (armed) {
        // Heard, with nothing to go back from in the focused window.
        await app.back();
        await app.waitFor("Log: second:false,second:false");
      } else {
        await expect(() => app.back()).rejects.toMatchObject({ code: "ERR_NSH_TEST_NO_BACK" });
      }
      expect(app.shows("main detail")).toBe(true);

      await app.press("id:main-focus");
      await app.back();
      await app.waitFor("main detail", { state: "gone" });
      expect(app.shows("main home")).toBe(true);
    });

    test(`the mouse's back button with ${how} goes back in the window it is pressed in on ${platform}`, async () => {
      const app = await open("./MainWindow.tsx", { platform });
      await app.press("id:main-push");
      await app.press("id:main-open-second");
      await app.press("id:second-push");
      await app.waitFor("second detail");
      if (armed) await app.press("id:main-arm-false");
      await app.press("id:second-focus", { button: "back" });
      await app.waitFor("second detail", { state: "gone" });
      expect(app.shows("main detail")).toBe(true);
      await app.press("id:main-focus", { button: "back" });
      await app.waitFor("main detail", { state: "gone" });
      if (armed) expect(app.shows("Log: main:false,main:false")).toBe(true);
    });
  }

  test(`Escape with nothing to go back from in the focused window leaves the others on ${platform}`, async () => {
    const app = await open("./MainWindow.tsx", { platform });
    await app.press("id:main-push");
    await app.press("id:main-open-second");
    await app.waitFor("second home");
    await app.press("id:second-focus");
    await app.keyboard.press("escape");
    expect(app.shows("main detail")).toBe(true);
  });
}
