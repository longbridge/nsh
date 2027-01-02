import { expect, open, test } from "nsh/test";

test("DataTable reports the selected cells of a range to screen readers", async () => {
  const app = await open("./App.tsx");
  await app.press("id:case-base-data-table");
  const selected = (cell: string) => app.accessibility(`role:cell[Cell ${cell}]`)!.selected;
  await app.press("id:select-range");
  expect(selected("1:name fig")).toBe(true);
  expect(selected("1:qty 2")).toBe(true);
  expect(selected("2:name pear")).toBe(true);
  expect(selected("2:qty 3")).toBe(true);
  expect(selected("2:act go")).toBe(false);
  await app.press("id:select");
  expect(selected("1:name fig")).toBe(false);
  expect(selected("2:qty 3")).toBe(true);
});
