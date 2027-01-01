import { expect, open, test } from "nsh/test";

test("an input keeps its default value until the app first gives it one", async () => {
  const app = await open("./Initial.tsx");
  const values = () => [app.value("id:bound"), app.value("id:spread")];
  expect(values()).toEqual(["first", "first"]);
  await app.press("Give");
  expect(values()).toEqual(["given", "given"]);
  await app.press("Take back");
  expect(values()).toEqual(["", ""]);
});
