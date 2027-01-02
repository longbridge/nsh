import { expect, open, test } from "nsh/test";

test("drag the sidebar shut and reopen it with the same divider", async () => {
  const app = await open("./App.tsx", { platform: "windows", width: 400, height: 200 });
  const width = () => app.layout("id:sidebar")!.width;
  expect(width()).toBe(150);
  await app.drag("label:Divider", { x: -110, y: 0 });
  expect(width()).toBe(0);
  await app.drag("label:Divider", { x: 80, y: 0 });
  expect(width()).toBe(80);
});
