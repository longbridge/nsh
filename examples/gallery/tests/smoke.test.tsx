// The smoke set a pull request runs on a real platform (`nsh test --target
// macos|web`, `.github/workflows/macos.yml`, `rust-app.yml`): typing, the
// focus a press gives, the keymap's shortcuts, Tab to a text's links, inputs
// under an effect. Each case is a regression a platform once had while headless
// runs passed. Keep it small: it runs on every pull request that touches a
// platform.
import { expect, open, test } from "nsh/test";

const desktop = { platform: "macos", width: 500, height: 220 } as const;

test("typing goes to the input pressed, whatever the press restacks", async () => {
  const app = await open("./fixtures/smoke-restack-focus.tsx", desktop);
  await app.type("input-b", "X");
  await app.type("input-a", "Y");
  await app.waitFor("text:a=Y b=X");
  expect(app.texts()).toContain("a=Y b=X");
});

test("the keymap hears undo, redo and select all", async () => {
  const app = await open("./fixtures/smoke-keymap.tsx", desktop);
  await app.keyboard.press("mod+z");
  await app.keyboard.press("mod+shift+z");
  await app.keyboard.press("mod+a");
  await app.waitFor("text:/log: .*mod\\+a/");
  expect(app.texts()).toContain("log: mod+z mod+shift+z mod+a");
});

test("a press on a button leaves the input editing but in a browser, and a row that dismisses the keyboard takes the keys", async () => {
  const app = await open("./fixtures/smoke-press-blur.tsx", desktop);
  // In a browser a press outside a field ends its editing, as on any page: the
  // key after it is the shortcut's.
  const web = app.count("id:web") > 0;
  const [typed, shortcuts] = web ? ["a", 1] : ["ak", 0];
  await app.type("id:field", "a");
  await app.press("id:button");
  await app.keyboard.press("k");
  await app.waitFor(`text:/shortcut: ${shortcuts}/`);
  expect(app.value("id:field")).toBe(typed);
  await app.press("id:row");
  await app.waitFor("text:/rows: 1/");
  await app.keyboard.press("k");
  await app.waitFor(`text:/shortcut: ${shortcuts + 1}/`);
  expect(app.value("id:field")).toBe(typed);
});

test("Tab reaches the links in a text and Return presses them", async () => {
  const app = await open("./fixtures/smoke-links.tsx", desktop);
  await app.waitFor("text:/ask for/");
  for (let stop = 0; stop < 5; stop++) {
    await app.keyboard.press("tab");
    await app.keyboard.press("enter");
  }
  await app.waitFor("text:/after/");
  await app.keyboard.press("shift+tab");
  await app.keyboard.press("enter");
  await app.waitFor("text:/after help/");
  expect(app.texts()).toContain("pressed: before guide notes help after help");
});

const same = (a: Uint8Array, b: Uint8Array) => a.length === b.length && a.every((byte, i) => byte === b[i]);

test("an effect shows what is typed in its inputs", async () => {
  const app = await open("./fixtures/smoke-effect-input.tsx", { ...desktop, height: 260 });
  // A page's effects draw no form fields.
  if (app.count("id:web")) return;
  // Headless nothing is drawn, and a screenshot rejects.
  let before = await app.screenshot().catch((error) => {
    if (String(error).includes("needs a real platform")) return null;
    throw error;
  });
  if (!before) return;
  const shows = async (step: string) => {
    const typed = await app.screenshot();
    expect({ step, changed: !same(typed, before!) }).toEqual({ step, changed: true });
    // The picture taken again once the platform drew everything is the same.
    await app.keyboard.press("mod+j");
    expect({ step, complete: same(typed, await app.screenshot()) }).toEqual({ step, complete: true });
    before = typed;
  };
  await app.type("id:line", "Ada");
  await shows("a line typed");
  await app.keyboard.press("mod+a");
  await shows("the line selected");
  await app.type("id:area", "one");
  await shows("a paragraph typed");
  for (const n of [1, 2]) {
    await app.keyboard.press("mod+k");
    await shows(`a paragraph the app added: ${n}`);
  }
});

test("a screenshot leaves the keys to an input in an effect", async () => {
  const app = await open("./fixtures/smoke-effect-focus.tsx", desktop);
  // A page's effects draw no form fields.
  if (app.count("id:web")) return;
  await app.type("id:line", "Ada");
  // Headless nothing is drawn, and a screenshot rejects.
  await app.screenshot().catch((error) => {
    if (!String(error).includes("needs a real platform")) throw error;
  });
  await app.keyboard.press("backspace");
  await app.waitFor("text:/value: Ad, blurs: 0/");
  expect(app.value("id:line")).toBe("Ad");
});
