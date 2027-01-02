import { expect, open, test } from "nsh/test";

test("a style a scroll view drives follows its offset", async () => {
  const app = await open("./AnimatedScroll.tsx");
  expect(app.viewStyle("id:bar")!.opacity).toBe(0);
  await app.scroll("id:page", 50);
  expect(app.viewStyle("id:bar")!.opacity).toBeCloseTo(0.5);
  await app.scroll("id:page", 300);
  expect(app.viewStyle("id:bar")!.opacity).toBe(1);
});
