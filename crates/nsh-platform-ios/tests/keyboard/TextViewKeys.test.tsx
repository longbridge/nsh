// A view that listens with `onTextInput` still hears the keys that type
// nothing as `onKeyDown`: UIKit gives those a name for their characters.
import { open, test } from "nsh/test";

test("a view that takes text hears arrows, Page Down, function keys and Escape", async () => {
  const app = await open("./TextViewKeys.tsx");
  // A real touch: the pad takes no presses, which `press` needs.
  await app.drag("id:pad", { x: 0, y: 0 });
  for (const key of ["left", "down", "home", "pagedown", "f5", "escape", "a", "backspace", "enter"]) await app.keyboard.press(key);
  await app.waitFor("text:heard: ArrowLeft ArrowDown Home PageDown F5 Escape Backspace Enter");
});
