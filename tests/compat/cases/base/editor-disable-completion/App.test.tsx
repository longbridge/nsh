import { expect, open, test } from "nsh/test";

test("turning completion off gives Enter back to the editor", async () => {
  const app = await open("./App.tsx", { platform: "macos" });
  await app.type("label:Code", "pr");
  await app.waitFor("print");
  await app.keyboard.press("f5");
  await app.waitFor("Completion off");
  expect(app.shows("print")).toBe(false);
  await app.type("label:Code", " ");
  await app.keyboard.press("enter");
  await app.waitFor('Value "pr \\n"');

  await app.keyboard.press("f5");
  await app.waitFor("Completion on");
  await app.type("label:Code", "pr");
  await app.waitFor("print");
  await app.keyboard.press("enter");
  await app.waitFor('Value "pr \\nprint"');
});
