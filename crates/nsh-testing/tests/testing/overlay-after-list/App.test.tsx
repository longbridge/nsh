// An overlay after a list comes after its last row in the Tab order, whichever of the list's recycled cells shows it.
import { expect, open, test } from "nsh/test";

/** Where `count` Tabs go from row `first`, once the last row is gone. */
async function walk(params: object, count: number, first = 1) {
  const app = await open("./App.tsx", { platform: "macos", width: 320, height: 480, host: { params } } as never);
  const trail = () => app.texts().find((text) => text.startsWith("trail"))!;
  await app.press("Delete last");
  for (let i = 0; i < 12 && !trail().endsWith(`Row ${first}`); i++) await app.keyboard.press("Tab");
  const before = trail().length;
  for (let i = 0; i < count; i++) await app.keyboard.press("Tab");
  return trail().slice(before);
}

test("a list in its parent's viewport", async () => {
  expect(await walk({ list: "parent" }, 3)).toBe(" > Row 2 > Undo > Delete last");
});

for (const horizontal of [false, true]) {
  test(`a ${horizontal ? "horizontal" : "vertical"} list that scrolls as the focus goes`, async () => {
    const rows = Array.from({ length: 10 }, (_, i) => ` > Row ${i + 2}`).join("");
    expect(await walk({ list: "own", horizontal }, 12)).toBe(`${rows} > Undo > Delete last`);
  });
}

test("an inverted list, whose first row is the last on screen", async () => {
  expect(await walk({ list: "own", inverted: true }, 6, 5)).toBe(
    " > Row 4 > Row 3 > Row 2 > Row 1 > Undo > Delete last",
  );
});
