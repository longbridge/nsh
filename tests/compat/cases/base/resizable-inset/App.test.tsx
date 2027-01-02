import { expect, open, test } from "nsh/test";

test("the horizontal divider leaves space on the left", async () => {
  const app = await open("./App.tsx", { platform: "windows", width: 400, height: 200 });
  const divider = app.layout("label:Divider")!;
  expect(divider.x).toBe(32);
  expect(divider.width).toBe(368);
});
