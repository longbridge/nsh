import { expect, open, test } from "nsh/test";

test("the children stay between the pages and Next as both change", async () => {
  const app = await open("./App.tsx");
  const row = () => app.texts().slice(2).join(" ");
  expect(row()).toBe("‹ 1 … 5 6 7 … 12 words the end ›");
  await app.press("First");
  expect(row()).toBe("‹ 1 … 5 6 7 … 12 the end ›");
  await app.press("Pages");
  expect(row()).toBe("‹ 1 … 4 5 6 7 8 … 12 the end ›");
  await app.press("First");
  expect(row()).toBe("‹ 1 … 4 5 6 7 8 … 12 words the end ›");
  await app.press("Pages");
  expect(row()).toBe("‹ 1 … 3 4 5 6 7 8 9 … 12 words the end ›");
});
