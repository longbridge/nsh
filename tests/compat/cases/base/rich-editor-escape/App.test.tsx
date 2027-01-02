import { open, test } from "nsh/test";

test("Escape leaves a gap cursor between two horizontal rules", async () => {
  const app = await open("./App.tsx");
  await app.type("id:editor", "");
  await app.keyboard.press("ctrl+home");
  await app.keyboard.press("end");
  await app.keyboard.press("right");
  await app.waitFor("node 4-5");
  await app.keyboard.press("escape");
  await app.waitFor("gapcursor 5-5");
  await app.type("id:editor", "z");
  await app.waitFor("text 7-7");
});
