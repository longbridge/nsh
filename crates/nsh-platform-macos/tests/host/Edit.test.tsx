// An Editor's own undo and redo on the macOS host with the app in the
// background (`nsh test crates/nsh-platform-macos/tests/host --target macos`,
// also with `--foreground`), under a menu whose Undo and Redo could take
// the keys first. For the macOS host only, like `App.test.tsx`: it asserts
// the app runs there.
import { expect, open, test } from "nsh/test";

test("Command+Z undoes an Editor's typing and Shift+Command+Z redoes it", async () => {
  const app = await open("./Edit.tsx");
  await app.waitFor("text:/^Real host: (true|false)$/");
  expect(app.shows("Real host: true")).toBe(true);
  // The editor's row of text, as the Editor demo's tests press it.
  await app.press("text:one");
  await app.keyboard.press("mod+down");
  await app.keyboard.press("x");
  await app.waitFor("Text: onex");
  await app.keyboard.press("mod+z");
  await app.waitFor("Text: one");
  await app.keyboard.press("shift+mod+z");
  await app.waitFor("Text: onex");
});

test("Editor pastes the same text Clipboard.readText sees and cuts back to the test", async () => {
  const app = await open("./Edit.tsx", { clipboard: "mock" });
  await app.waitFor("Initial: [mock]");
  await app.press("text:one");
  await app.keyboard.press("mod+down");
  await app.keyboard.press("mod+v");
  await app.waitFor("Text: onemock");
  await app.keyboard.press("mod+a");
  await app.keyboard.press("mod+x");
  await app.waitUntil(() => app.clipboard() === "onemock");
  await app.press("id:field");
  await app.keyboard.press("mod+v");
  await app.waitFor("Field: [onemock]");
});

for (const [id, label] of [["field", "Field"], ["area", "Area"]] as const) {
  test(`${id} copies, cuts and pastes on the test clipboard`, async () => {
    const app = await open("./Edit.tsx", { clipboard: "seed" });
    await app.type(`id:${id}`, "alpha");
    await app.keyboard.press("mod+a");
    await app.keyboard.press("mod+c");
    await app.waitUntil(() => app.clipboard() === "alpha");
    expect(app.shows(`${label}: [alpha]`)).toBe(true);
    await app.keyboard.press("Right");
    await app.keyboard.press("b");
    await app.waitFor(`${label}: [alphab]`);
    await app.keyboard.press("mod+a");
    await app.keyboard.press("mod+x");
    await app.waitFor(`${label}: []`);
    expect(app.clipboard()).toBe("alphab");
    await app.keyboard.press("mod+v");
    await app.waitFor(`${label}: [alphab]`);
  });
}

test("a fresh clipboard leaves the selection intact on paste", async () => {
  const app = await open("./Edit.tsx");
  await app.waitFor("Initial: []");
  await app.press("text:one");
  await app.keyboard.press("mod+a");
  await app.keyboard.press("mod+v");
  await app.keyboard.press("mod+c");
  await app.waitUntil(() => app.clipboard() === "one");
});

test("a native paste reports the test item's HTML and inserts its text once", async () => {
  const app = await open("./Edit.tsx");
  await app.press("id:write");
  await app.waitUntil(() => app.clipboard() === "bold");
  await app.press("id:area");
  await app.keyboard.press("mod+v");
  await app.waitFor("HTML: [<b>bold</b>]");
  await app.waitFor("Area: [bold]");
});

test("the secure field editor pastes the test text and keeps its selection private", async () => {
  const app = await open("./Edit.tsx", { clipboard: "seed" });
  await app.type("id:masked", "a");
  await app.keyboard.press("mod+v");
  await app.waitFor("Masked length: 5");
  await app.keyboard.press("mod+a");
  await app.keyboard.press("mod+c");
  await app.keyboard.press("mod+x");
  expect(app.clipboard()).toBe("seed");
  expect(app.shows("Masked length: 5")).toBe(true);
});
