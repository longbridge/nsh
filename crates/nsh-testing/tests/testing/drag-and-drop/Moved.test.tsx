import { expect, open, test } from "nsh/test";

const app = () => open("./Moved.tsx", { platform: "macos", width: 400, height: 400 });

// The source's middle is at 10, 10.
const to = (x: number, y: number) => ({ x: x - 10, y: y - 10 });

test("a box moved by an animated value refuses no drop where it shows", async () => {
  const a = await app();
  await a.drag("id:source", to(150, 40));
  expect(a.shows("Dropped: animated")).toBe(true);
});

test("a box in a mirrored list refuses no drop where it shows", async () => {
  const a = await app();
  // Laid out from 0 to 100, drawn from 20 to 120.
  await a.drag("id:source", to(110, 80));
  expect(a.shows("Dropped: mirrored")).toBe(true);
});

for (const [name, top] of [["own", 100], ["parent", 200]] as const)
  test(`a sticky row clips where it sticks (${name})`, async () => {
    for (const [y, heard] of [[60, "none"], [20, name]] as const) {
      const a = await app();
      await a.scroll(`id:${name}`, 200);
      await a.drag("id:source", to(50, top + y));
      expect(a.shows(`Dropped: ${heard}`)).toBe(true);
    }
  });
