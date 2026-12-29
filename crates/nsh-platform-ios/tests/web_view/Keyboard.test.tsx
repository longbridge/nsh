// Run with --target ios, on a simulator that shows the software keyboard: a
// page that is not scrollable moves up to show its focused field where the
// keyboard covers the web view, and stays in place in a web view the app ends
// above the keyboard.
import { type App, expect, open, test } from "nsh/test";

/** How far the page is scrolled up and how tall it is, as it says. */
function page(app: App): [number, number] {
  const said = app.texts().find((text) => / of \d+$/.test(text)) ?? "0 of 0";
  const [up, height] = said.split(" of ").map(Number);
  return [up, height];
}

/** How tall the keyboard is over the app, as it says. */
function keyboard(app: App): number {
  const said = app.texts().find((text) => text.startsWith("keyboard ")) ?? "keyboard 0";
  return Number(said.slice(9)) || 0;
}

async function focusField(app: App) {
  // WebKit's first page in a process that just started can take a while.
  await app.waitUntil(() => page(app)[1] > 0, { timeout: 30_000 });
  const [, tall] = page(app);
  await app.press("id:field");
  // With a hardware keyboard only its bar shows, at most some 70 points tall.
  try {
    await app.waitUntil(() => keyboard(app) > 150);
  } catch {
    throw new Error(
      `no software keyboard showed (keyboard ${keyboard(app)} points), which these tests need. ` +
        "The simulator shows none while a hardware keyboard is connected (I/O > Keyboard), or once " +
        "it has seen one (App.test.tsx types on one): `xcrun simctl spawn <udid> defaults delete " +
        "com.apple.keyboard.preferences HardwareKeyboardLastSeen` makes it forget",
    );
  }
  // The keyboard makes the page shorter.
  await app.waitUntil(() => page(app)[1] < tall);
  await app.wait(1000);
  return tall;
}

test("the keyboard over the web view: the page shows its field, and comes back", async () => {
  const app = await open("./Keyboard.tsx");
  const tall = await focusField(app);
  const [up, height] = page(app);
  // Its end is where the keyboard starts.
  expect(up).toBeGreaterThan(100);
  expect(Math.abs(up + height - tall)).toBeLessThanOrEqual(40);
  await app.press("id:blur");
  await app.waitUntil(() => page(app)[0] === 0 && page(app)[1] === tall);
}, 60_000);

test("a web view that ends above the keyboard keeps its page in place", async () => {
  const app = await open("./Keyboard.tsx");
  await app.press("id:fits");
  const tall = await focusField(app);
  expect(page(app)[0]).toBe(0);
  await app.press("id:blur");
  await app.waitUntil(() => page(app)[0] === 0 && page(app)[1] === tall);
}, 60_000);
