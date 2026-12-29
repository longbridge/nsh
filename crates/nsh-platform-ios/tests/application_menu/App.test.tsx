// The application menu is UIKit's main menu: a key on a hardware keyboard
// chooses its item once, and leaves what a text field or an input method
// takes to them.
import { expect, open, test } from "nsh/test";

type App = Awaited<ReturnType<typeof open>>;

/** Presses `keys`, then a shortcut known to work: `log` is all they chose. */
async function chooses(app: App, keys: string[], log: string) {
  for (const key of [...keys, "mod+f"]) await app.keyboard.press(key);
  await app.waitFor(`text:log:${log}[find]`);
}

test("a shortcut chooses its item once, over the system's own", async () => {
  const app = await open("./App.tsx");
  await chooses(app, ["mod+k", "mod+shift+]", "mod+a", "mod+l"], "[refresh][next][all][browse]");
});

test("a key the keymap binds runs the binding alone, a disabled item nothing", async () => {
  const app = await open("./App.tsx");
  await chooses(app, ["mod+j", "mod+d"], "[keymap j]");
});

test("a text field keeps its editing keys, and items their `when`", async () => {
  const app = await open("./App.tsx");
  await app.type("id:field", "7");
  await app.waitFor("text:value:7");
  await chooses(app, ["mod+k", "mod+a", "mod+l"], "[refresh]");
});

test("an input method composing keeps the keys", async () => {
  const app = await open("./App.tsx");
  await app.type("id:field", "7");
  await app.waitFor("text:value:7");
  await app.compose("id:field", "ni");
  await app.keyboard.press("mod+k");
  await app.wait(500);
  expect(app.shows("text:log:")).toBe(true);
});

test("a menu set again replaces the items, and null removes them", async () => {
  const app = await open("./App.tsx");
  await app.press("id:change");
  await chooses(app, ["mod+k"], "[changed]");
  await app.press("id:remove");
  await app.keyboard.press("mod+k");
  await app.keyboard.press("mod+j");
  await app.waitFor("text:log:[changed][find][keymap j]");
});
