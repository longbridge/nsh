import { expect, open, test } from "nsh/test";

test("DiffView file buttons tell screen readers which files are expanded", async () => {
  const app = await open("./App.tsx");
  await app.press("id:case-base-diff-reveal");
  const header = "role:button[/a\\.txt/]";
  expect(app.accessibility(header)?.expanded).toBe(true);
  await app.press(header);
  expect(app.accessibility(header)?.expanded).toBe(false);
  expect(app.accessibility("role:button[/b\\.txt/]")?.expanded).toBe(true);
  await app.press(header);
  expect(app.accessibility(header)?.expanded).toBe(true);
});
