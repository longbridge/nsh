import { expect, open, test } from "nsh/test";

// Where a press leaves the keyboard focus: a control takes none from the
// pointer, and neither does the page, so it stays; a `focusable` view that is
// no control takes it, and a text to select clears it.
const stops = ["button", "chart", "slider"];
for (const from of ["button", "slider"]) {
  for (const [on, left] of [["button", from], ["slider", from], ["chart", "chart"], ["page", from], ["text", "none"]]) {
    test(`a press on the ${on} with the focus on the ${from}`, async () => {
      const app = await open("./PressFocus.tsx", { width: 400, height: 400 });
      await app.waitFor("Focus: none");
      for (const _ of stops.slice(0, stops.indexOf(from) + 1)) await app.keyboard.press("tab");
      await app.waitFor(`Focus: ${from}`);
      await app.drag(`id:${on}`, { x: 0, y: 0 });
      await app.wait(100);
      expect(app.texts()).toContain(`Focus: ${left}`);
    });
  }
}

test("a slider pressed with the mouse still takes the arrows", async () => {
  const app = await open("./PressFocus.tsx", { width: 400, height: 400 });
  await app.waitFor("Focus: none");
  for (const _ of stops) await app.keyboard.press("tab");
  await app.drag("id:slider", { x: 0, y: 0 });
  await app.waitFor("Value: 50");
  await app.keyboard.press("right");
  await app.waitFor("Value: 51");
});

// It takes every key while it has the focus: left there, it would record the
// app's next shortcut.
test("a press on the page ends the recording of a shortcut", async () => {
  const app = await open("./PressFocus.tsx", { width: 400, height: 400 });
  await app.waitFor("Focus: none");
  for (const _ of [...stops, "shortcut"]) await app.keyboard.press("tab");
  await app.waitFor("Focus: shortcut");
  await app.drag("id:page", { x: 0, y: 0 });
  await app.waitFor("Focus: none");
});
