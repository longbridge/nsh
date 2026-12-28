import { expect, open, test } from "nsh/test";

// The newest modal takes the keys: Escape reaches the dialog, not the field
// under it that still had the focus (#2291), on every platform.
for (const platform of ["ios", "android", "macos", "windows", "linux", "web"] as const) {
  for (const field of ["editor", "input"]) {
    test(`escape closes a dialog opened while the ${field} has the focus on ${platform}`, async () => {
      const app = await open("./App.tsx", { platform });
      await app.type(`id:${field}`, "hello");
      await app.press("id:open");
      await app.waitFor("In dialog");
      await app.keyboard.press("escape");
      await app.waitFor("Cancelled: 1");
      expect(app.shows("In dialog")).toBe(false);
    });
  }
}

// The user cannot reach the fields either, until the dialog is gone.
for (const platform of ["ios", "macos"] as const) {
  test(`a dialog keeps text from the fields under it on ${platform}`, async () => {
    const app = await open("./App.tsx", { platform });
    await app.press("id:open");
    for (const field of ["id:editor", "id:input"]) {
      for (const step of [() => app.type(field, "x"), () => app.clear(field), () => app.submit(field)]) {
        await expect(step).rejects.toMatchObject({ code: "ERR_NSH_TEST_COVERED" });
      }
      expect(app.value(field)).toBe("");
    }
    await app.keyboard.press("escape");
    for (const field of ["id:editor", "id:input"]) {
      await app.type(field, "x");
      expect(app.value(field)).toBe("x");
    }
  });
}

// A sheet of iOS leaves the page usable up to its `largestUndimmedDetent`.
for (const [platform, detent, usable] of [
  ["ios", "medium", true],
  ["ios", "large", false],
  ["macos", "medium", false],
] as const) {
  test(`typing behind a ${detent} sheet on ${platform} ${usable ? "works" : "fails"}`, async () => {
    const app = await open("./App.tsx", { platform });
    await app.press(`id:${detent}`);
    const type = () => app.type("id:input", "x");
    if (usable) await type();
    else await expect(type).rejects.toMatchObject({ code: "ERR_NSH_TEST_COVERED" });
    expect(app.value("id:input")).toBe(usable ? "x" : "");
  });
}
