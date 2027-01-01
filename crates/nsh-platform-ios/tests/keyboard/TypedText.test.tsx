// A view that listens with `onTextInput` takes text through a hidden text
// field: each character a keyboard puts there reaches the app once, as it was
// typed. A Tab is no text, and an arrow key moves the field's caret nowhere.
import { open, test } from "nsh/test";

test("what is typed reaches a view that listens with onTextInput", async () => {
  const app = await open("./TypedText.tsx");
  // A real touch: the pad takes no presses, which `press` needs.
  await app.drag("id:pad", { x: 0, y: 0 });
  for (const key of ["a", "left", "shift+b", "up", "space", "tab", "shift+'", "-", "-"]) await app.keyboard.press(key);
  await app.waitFor('text:typed:[a][B][ ]["][-][-]');
});
