import { expect, open, test } from "nsh/test";

// On desktop OSes (macOS, Windows, Linux), app.back() dismisses open overlays
// (such as Popover and Menu) and closeOnEscape dialog windows first, matching
// native desktop hosts, before firing BackHandler, popping a NavStack, closing
// a Dialog, or rejecting with ERR_NSH_TEST_NO_BACK.
for (const platform of ["macos", "windows", "linux"] as const) {
  test(`back closes a popover before firing BackHandler or popping a stack on ${platform}`, async () => {
    const app = await open("./App.tsx", { platform });
    await app.press("id:push-detail");
    await app.waitFor("Detail page");
    await app.press("id:arm-back");
    await app.press("id:open-popover");
    await app.waitFor("Popover body");

    // First back closes the popover without firing BackHandler or popping Detail.
    await app.back();
    await app.waitFor("Popover body", { state: "gone" });
    expect(app.shows("Detail page")).toBe(true);
    expect(app.shows("Back hits: 0")).toBe(true);

    // Next back reaches BackHandler now that the popover is closed.
    await app.back();
    await app.waitFor("Back hits: 1");
    expect(app.shows("Detail page")).toBe(true);

    // Without BackHandler, back pops the navigation stack, then rejects at root.
    await app.press("id:disarm-back");
    await app.back();
    expect(app.shows("Detail page")).toBe(false);
    expect(app.shows("Home page")).toBe(true);
    await expect(() => app.back()).rejects.toMatchObject({ code: "ERR_NSH_TEST_NO_BACK" });
  });

  test(`a back listener that returns false lets the stack pop on ${platform}`, async () => {
    const app = await open("./App.tsx", { platform });
    await app.press("id:push-detail");
    await app.waitFor("Detail page");
    await app.press("id:arm-fall-back");

    // The listener hears the press and declines it: the default back (the
    // top stack pops) still runs after it (#9242). The stack is at home
    // now, and the listener went with the detail page it was armed on.
    await app.back();
    await app.waitFor("Fall hits: 1");
    expect(app.shows("Detail page")).toBe(false);
    expect(app.shows("Home page")).toBe(true);
  });

  test(`the mouse's back button closes a popover before popping a stack on ${platform}`, async () => {
    const app = await open("./App.tsx", { platform });
    await app.press("id:push-detail");
    await app.waitFor("Detail page");
    await app.press("id:open-popover");
    await app.waitFor("Popover body");

    await app.press("id:arm-back", { button: "back" });
    await app.waitFor("Popover body", { state: "gone" });
    expect(app.shows("Detail page")).toBe(true);

    await app.press("id:arm-back", { button: "back" });
    expect(app.shows("Home page")).toBe(true);
  });

  test(`back closes a menu before popping a stack on ${platform}`, async () => {
    const app = await open("./App.tsx", { platform });
    await app.press("id:push-detail");
    await app.waitFor("Detail page");
    await app.press("id:open-menu");
    await app.waitFor("Menu action");

    await app.back();
    await app.waitFor("Menu action", { state: "gone" });
    expect(app.shows("Detail page")).toBe(true);

    await app.back();
    expect(app.shows("Detail page")).toBe(false);
    expect(app.shows("Home page")).toBe(true);
    await expect(() => app.back()).rejects.toMatchObject({ code: "ERR_NSH_TEST_NO_BACK" });
  });

  test(`back closes a popover with a focused input without popping the page on ${platform}`, async () => {
    const app = await open("./App.tsx", { platform });
    await app.press("id:push-detail");
    await app.waitFor("Detail page");
    await app.press("id:open-popover");
    await app.waitFor("Popover body");
    await app.type("id:popover-field", "hi");

    await app.back();
    await app.waitFor("Popover body", { state: "gone" });
    expect(app.shows("Detail page")).toBe(true);

    await app.back();
    expect(app.shows("Detail page")).toBe(false);
    await expect(() => app.back()).rejects.toMatchObject({ code: "ERR_NSH_TEST_NO_BACK" });
  });
}

for (const platform of ["macos", "windows", "linux"] as const) {
  test(`back closes overlays in an implicit desktop window and rejects once closed on ${platform}`, async () => {
    const app = await open("./ImplicitWindow.tsx", { platform });
    await app.press("id:open-popover");
    await app.waitFor("Popover body");
    await app.back();
    await app.waitFor("Popover body", { state: "gone" });

    await app.press("id:open-menu");
    await app.waitFor("Menu action");
    await app.back();
    await app.waitFor("Menu action", { state: "gone" });

    await expect(() => app.back()).rejects.toMatchObject({ code: "ERR_NSH_TEST_NO_BACK" });
  });

  test(`back closes an overlay then a dialog window before popping the main stack on ${platform}`, async () => {
    const app = await open("./DialogWindow.tsx", { platform });
    await app.press("id:push-detail");
    await app.waitFor("Detail page");
    await app.press("id:open-dialog-window");
    await app.waitFor("Dialog window");
    await app.press("id:open-dialog-popover");
    await app.waitFor("Dialog popover body");

    await app.back();
    await app.waitFor("Dialog popover body", { state: "gone" });
    expect(app.shows("Dialog window")).toBe(true);

    await app.back();
    await app.waitFor("Dialog window", { state: "gone" });
    expect(app.shows("Detail page")).toBe(true);

    await app.back();
    expect(app.shows("Detail page")).toBe(false);
    expect(app.shows("Home page")).toBe(true);
    await expect(() => app.back()).rejects.toMatchObject({ code: "ERR_NSH_TEST_NO_BACK" });
  });
}

for (const [name, content] of [
  ["popover", "Popover body"],
  ["menu", "Menu action"],
  ["select", "Alpha"],
] as const) {
  test(`Shift+Tab after Escape continues from the clicked ${name} trigger on Windows`, async () => {
    const app = await open("./ImplicitWindow.tsx", { platform: "windows" });
    await app.press(`id:open-${name}`);
    await app.waitFor(content);
    await app.keyboard.press("escape");
    await app.waitFor(content, { state: "gone" });
    await app.keyboard.press("shift+tab");
    expect(app.texts()).toContain(`Focus: ${name}`);
  });
}

for (const platform of ["ios", "android"] as const) {
  test(`mobile back closes a popover, pops the stack, and rejects at root on ${platform}`, async () => {
    const app = await open("./App.tsx", { platform });
    await app.press("id:push-detail");
    await app.waitFor("Detail page");
    await app.press("id:open-popover");
    await app.waitFor("Popover body");

    await app.back();
    await app.waitFor("Popover body", { state: "gone" });
    expect(app.shows("Detail page")).toBe(true);

    await app.back();
    expect(app.shows("Detail page")).toBe(false);
    expect(app.shows("Home page")).toBe(true);
    await expect(() => app.back()).rejects.toMatchObject({ code: "ERR_NSH_TEST_NO_BACK" });
  });
}

// The desktops send Escape first, the others the back button (the browser's
// on the web): both go to the popover before the dialog it is in.
for (const platform of ["macos", "windows", "linux", "ios", "android", "web"] as const) {
  test(`back closes a popover inside a dialog before closing the dialog on ${platform}`, async () => {
    const app = await open("./App.tsx", { platform });
    await app.press("id:open-dialog");
    await app.waitFor("Dialog body");
    await app.press("id:open-dialog-popover");
    await app.waitFor("Dialog popover body");

    await app.back();
    await app.waitFor("Dialog popover body", { state: "gone" });
    expect(app.shows("Dialog body")).toBe(true);

    await app.back();
    await app.waitFor("Dialog body", { state: "gone" });
    await expect(() => app.back()).rejects.toMatchObject({ code: "ERR_NSH_TEST_NO_BACK" });
  });
}
