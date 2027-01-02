import { expect, open, test } from "nsh/test";

// Where a press leaves the keyboard focus, as AppKit does: a control takes none
// from the pointer, and neither does the page, a plain text or a disabled
// control, so it stays on a control, a link or a field; a `focusable` view that
// is no control takes it, and a text to select clears it, but not from a field
// (Cmd+C copies around a chat's composer).
const stops = ["button", "chart", "slider", "shortcut", "link", "field"];
for (const from of ["button", "slider", "link", "field"]) {
  for (const [on, left] of [["button", from], ["slider", from], ["chart", "chart"], ["page", from], ["label", from], ["disabled", from], ["text", from === "field" ? from : "none"]]) {
    test(`a press on the ${on} with the focus on the ${from}`, async () => {
      const app = await open("./PressFocus.tsx", { width: 400, height: 560 });
      await app.waitFor("Focus: none");
      for (const _ of stops.slice(0, stops.indexOf(from) + 1)) await app.keyboard.press("tab");
      await app.waitFor(`Focus: ${from}`);
      await app.drag(`id:${on}`, { x: 0, y: 0 });
      await app.wait(100);
      expect(app.texts()).toContain(`Focus: ${left}`);
    });
  }
}

test("a field still takes the keys after a press on the page and on a button", async () => {
  const app = await open("./PressFocus.tsx", { width: 400, height: 560 });
  await app.waitFor("Focus: none");
  for (const _ of stops) await app.keyboard.press("tab");
  await app.waitFor("Focus: field");
  await app.keyboard.press("a");
  await app.drag("id:page", { x: 0, y: 0 });
  await app.keyboard.press("b");
  await app.drag("id:button", { x: 0, y: 0 });
  await app.keyboard.press("c");
  await app.waitFor("Typed: abc");
});

test("a slider pressed with the mouse still takes the arrows", async () => {
  const app = await open("./PressFocus.tsx", { width: 400, height: 560 });
  await app.waitFor("Focus: none");
  for (const _ of stops.slice(0, 3)) await app.keyboard.press("tab");
  await app.drag("id:slider", { x: 0, y: 0 });
  await app.waitFor("Value: 50");
  await app.keyboard.press("right");
  await app.waitFor("Value: 51");
});

// It takes every key while it has the focus: left there, it would record the
// app's next shortcut.
test("a press on the page ends the recording of a shortcut", async () => {
  const app = await open("./PressFocus.tsx", { width: 400, height: 560 });
  await app.waitFor("Focus: none");
  for (const _ of stops.slice(0, 4)) await app.keyboard.press("tab");
  await app.waitFor("Focus: shortcut");
  await app.drag("id:page", { x: 0, y: 0 });
  await app.waitFor("Focus: none");
});
