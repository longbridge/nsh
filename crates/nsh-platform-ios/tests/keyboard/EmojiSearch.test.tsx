// The search field of an `EmojiPicker` has the software keyboard up while the
// user looks for an emoji: a tap on one chooses it and the field keeps the
// keyboard, as a `Command`'s or a `Combobox`'s does, rather than only hide it.
// A simulator with a hardware keyboard attached shows no software keyboard:
// then only the choice is checked.
import { expect, open, test } from "nsh/test";

test("an emoji is chosen on the first tap while its search field types", async () => {
  const app = await open("./EmojiSearch.tsx");
  await app.type("label:Search emoji", "zebra");
  await app.waitFor("text:🦓");
  await app.wait(800);
  const up = app.shows("text:keyboard:up");
  // A finger that lands on it and lifts without moving.
  await app.drag("text:🦓", { x: 0, y: 0 });
  await app.waitFor("text:chosen:zebra");
  await app.wait(500);
  if (up) expect(app.shows("text:keyboard:up")).toBe(true);
});
