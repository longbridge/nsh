// An app replaces the focused input with a new `autoFocus` one. The old
// field left the window before the new one took the focus, so the keyboard
// went down and came back, and what was typed meanwhile was lost. A
// simulator with a hardware keyboard attached shows no software keyboard:
// then only the focus and the text are checked.
import { expect, open, test } from "nsh/test";

test("the keyboard stays up as the focused input is replaced", async () => {
  const app = await open("./ReplacedInput.tsx");
  await app.waitFor("text:focused:1 text:");
  await app.wait(1000);
  await app.press("id:watch");
  await app.wait(200);
  const [before] = app.texts().filter((t) => t.startsWith("keyboard:"));
  for (const [i, key] of ["a", "b", "c"].entries()) {
    await app.press("id:replace");
    await app.waitFor(`text:focused:${i + 2} text:${"abc".slice(0, i)}`);
    await app.keyboard.press(key);
    await app.waitFor(`text:focused:${i + 2} text:${"abc".slice(0, i + 1)}`);
    await app.wait(500);
  }
  const [after] = app.texts().filter((t) => t.startsWith("keyboard:"));
  expect(after).toBe(before);
});
