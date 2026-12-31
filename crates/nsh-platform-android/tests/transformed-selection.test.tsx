// Run with --target android: a long press selects the word under the finger, however the text is scaled.
import { expect, open, test } from "nsh/test";
import type { Bounds } from "nsh";

type Selection = { text: string; bounds?: Bounds };

/** What a long press on place `i` of area `id` selects. */
async function select(id: string, i: number): Promise<Selection> {
  const app = await open("./TransformedSelection.tsx");
  await app.waitFor(`id:${id}-${i}`);
  await app.longPress(`id:${id}-${i}`);
  await app.waitUntil(() => app.texts().some((t) => t.startsWith("Selection: {")));
  return JSON.parse(app.texts().find((t) => t.startsWith("Selection: {"))!.slice("Selection: ".length));
}

const near = (a: number, b: number) => Math.abs(a - b) < 1;

for (const i of [0, 1, 2, 3]) {
  test(`a long press on scaled text selects the word under it (${i})`, async () => {
    const full = await select("full", i);
    const half = await select("half", i);
    const inner = await select("inner", i);
    expect(half.text).toBe(full.text);
    expect(inner.text).toBe(full.text);
    // In the area: undone for one that is scaled, applied to a text scaled in it.
    const [a, b, c] = [full, half, inner].map((s) => s.bounds!);
    expect(near(b.origin.x, a.origin.x) && near(b.size.width, a.size.width)).toBe(true);
    expect(near(c.origin.x, a.origin.x / 2) && near(c.size.width, a.size.width / 2)).toBe(true);
  });
}

test("the box of a selection follows its text as it is scaled", async () => {
  const full = await select("full", 1);
  const app = await open("./TransformedSelection.tsx");
  await app.waitFor("id:later-1");
  await app.longPress("id:later-1");
  const now = (): Selection | undefined => {
    const line = app.texts().find((t) => t.startsWith("Selection: {"));
    return line ? JSON.parse(line.slice("Selection: ".length)) : undefined;
  };
  const a = full.bounds!;
  await app.waitUntil(() => {
    const b = now()?.bounds;
    return !!b && near(b.origin.x, a.origin.x / 2) && near(b.size.width, a.size.width / 2);
  });
  expect(now()!.text).toBe(full.text);
});
