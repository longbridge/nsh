import { expect, open, test } from "nsh/test";

test("the crates of an app get random bytes from the page", async () => {
  const app = await open("./App.tsx", { platform: "web", width: 400, height: 300 });
  expect(app.texts()).toEqual(["getrandom 0.3: filled", "getrandom 0.4: filled"]);
  await app.dispose();
});
