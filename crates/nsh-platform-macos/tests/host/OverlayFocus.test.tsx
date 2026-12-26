// The keyboard focus between a window and an overlay shown in a panel of its
// own, on the macOS host (`nsh test crates/nsh-platform-macos/tests/host
// --target macos`). AppKit gives a pressed input the focus of its own window
// only: the input that had it in the other one loses it, and the keys go to
// the pressed one, as within one window.
import { expect, open, test } from "nsh/test";

const start = async () => {
  const app = await open("./OverlayFocus.tsx", { width: 400, height: 360 });
  await app.waitFor("id:area");
  return app;
};

test("a press moves the focus between a page and an overlay", async () => {
  const app = await start();
  for (const id of ["page", "line", "area", "page"]) {
    await app.type(`id:${id}`, "a");
  }
  await app.waitFor("Focus: +page -page +line -line +area -area +page");
  expect(app.value("id:page")).toBe("aa");
  expect(app.value("id:line")).toBe("a");
  expect(app.value("id:area")).toBe("a");
});

test("a press on the page ends the editing in an overlay", async () => {
  const app = await start();
  await app.type("id:line", "a");
  await app.press("id:anchor");
  await app.waitFor("Focus: +line -line");
});
