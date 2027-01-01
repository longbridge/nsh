import { expect, open, test } from "nsh/test";

// The field takes its keys itself: no view hears them, and the app binds
// none. Its Tab is the keyboard's all the same.
for (const typed of ["", "ab"]) {
  test(`Tab out of a field clicked ${typed ? "and typed in" : "only"} shows the focus`, async () => {
    const app = await open("./FieldTab.tsx", { width: 400, height: 300 });
    const color = () => app.viewStyle("id:button")?.backgroundColor;
    await app.drag("id:field", { x: 0, y: 0 });
    for (const key of typed) await app.keyboard.press(key);
    expect(color()).toBe("#ff0000ff");
    await app.keyboard.press("tab");
    await app.waitUntil(() => color() === "#00ff00ff");
  });
}

test("a click back in the field hides the focus until the next Tab", async () => {
  const app = await open("./FieldTab.tsx", { width: 400, height: 300 });
  const color = () => app.viewStyle("id:button")?.backgroundColor;
  await app.drag("id:field", { x: 0, y: 0 });
  await app.keyboard.press("tab");
  await app.waitUntil(() => color() === "#00ff00ff");
  await app.drag("id:field", { x: 0, y: 0 });
  await app.waitUntil(() => color() === "#ff0000ff");
  await app.keyboard.press("tab");
  await app.waitUntil(() => color() === "#00ff00ff");
});
