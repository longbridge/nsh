import { expect, open, test } from "nsh/test";

test("a table shows rows that each have a field of their own", async () => {
  const app = await open("./DataTableManyFields.tsx");
  await app.press("Load");
  const values = () => app.texts().filter((t) => t.startsWith("value"));
  expect(values()).toEqual(["value 0", "value 2"]);
  await app.press("Last row");
  await app.waitFor("value 19999");
  expect(values()).toEqual(["value 19999"]);
});
