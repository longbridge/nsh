import { expect, open, test } from "nsh/test";

test("a scroll view lays its children out itself until its content has a class", async () => {
  const app = await open("./App.tsx");
  const boxes = () =>
    ["bound", "spread"].map((id) => {
      const { y, height } = app.layout(`id:${id}`)!;
      return [y % 44, height];
    });
  expect(app.layout("id:plain")!.height).toBe(44);
  expect(boxes()).toEqual([[0, 44], [0, 44]]);
  await app.press("Give");
  expect(boxes()).toEqual([[4, 36], [4, 36]]);
  await app.press("Take back");
  // The container stays, without its class.
  expect(boxes().map(([y]) => y)).toEqual([0, 0]);
});
