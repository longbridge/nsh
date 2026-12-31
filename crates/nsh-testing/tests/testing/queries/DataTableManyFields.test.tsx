import { expect, open, test } from "nsh/test";

test("a table shows rows that each have a field of their own", async () => {
  const app = await open("./DataTableManyFields.tsx");
  await app.press("Load");
  expect(app.texts().filter((t) => t.startsWith("value"))).toEqual(["value 0", "value 2"]);
});
