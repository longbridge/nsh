import { expect, open, test } from "nsh/test";

const app = () => open("./Clipped.tsx", { platform: "windows", width: 400, height: 400 });

test("a drop beside a scroll view does not reach a child it clips", async () => {
  const a = await app();
  expect(a.layout("id:hidden")!.clipped).toBe(true);
  await a.drag("id:source", "id:sidebar");
  expect(a.shows("Heard: none")).toBe(true);
});

test("the child takes the drop once it is scrolled into view", async () => {
  const a = await app();
  await a.scroll("id:scroll", 120);
  await a.drag("id:source", "id:scroll");
  await a.waitFor("Heard: dropped");
});

test("a row the list's edge cuts takes a drop only on the part that shows", async () => {
  const a = await app();
  const source = a.layout("id:source")!;
  const row = a.layout("id:row-2")!;
  expect(row.clipped).toBe(true);
  // The list ends 20 into row 2, and the footer covers the rest of it.
  const to = (y: number) => ({ x: 0, y: row.y + y - (source.y + source.height / 2) });
  await a.drag("id:source", to(30));
  expect(a.shows("Heard: none")).toBe(true);
  await a.drag("id:source", to(10));
  await a.waitFor("Heard: row 2");
});
