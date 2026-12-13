// The Diff demo: `nsh/base`'s `DiffView` of an edited component, whose
// changes the app's navigator and actions walk through, revert and keep.
import { expect, open, test } from "nsh/test";

test("the first search move reveals the match after rendering a folded annotation", async () => {
  const app = await open("./fixtures/diff-search.tsx");
  await app.waitFor("Results -/1");
  expect(app.shows("id:note")).toBe(false);
  await app.press("Next");
  await app.waitFor("Results -/1 0/1");
  const viewport = app.layout("id:viewport")!;
  const visible = (height: number) => {
    const line = app.layout("text:target >> nth=0");
    return app.layout("id:note")?.height === height && !!line
      && line.y >= viewport.y && line.y + line.height <= viewport.y + viewport.height;
  };
  await app.waitUntil(() => visible(700));
  await app.press("Split");
  await app.waitUntil(() => visible(1200));
  const background = (pane: number) => app.spanStyle(`text:target >> nth=${pane}`).backgroundColor;
  expect(background(0)).toBeTruthy();
  expect(background(1)).toBe(background(0));
  await app.press("Shrink");
  await app.waitUntil(() => visible(20));
  expect(app.shows("Results -/1 0/1")).toBe(true);
});

for (const scheme of ["light", "dark"] as const) {
  test(`Patch search distinguishes matches on changed words in ${scheme} mode`, async () => {
    const app = await open("../App.tsx");
    await app.setColorScheme(scheme);
    await app.press("role:button[DiffView]");
    await app.press("Patch");
    await app.press("Unified");
    for (const word of ["retain", "remove"]) {
      const background = () => app.spanStyle(`text:${word}`).backgroundColor;
      await app.waitUntil(() => !!background());
      const changed = background();
      await app.type("label:Find in patch", word);
      await app.waitFor("1 match");
      const ordinary = background();
      expect(ordinary).toBeTruthy();
      expect(ordinary).not.toBe(changed);
      await app.press("label:Next match");
      await app.waitFor("1 of 1");
      expect(background()).toBeTruthy();
      expect(background()).not.toBe(ordinary);
      expect(background()).not.toBe(changed);
      await app.press("label:Find in patch");
      await app.clear("label:Find in patch");
      await app.waitFor("Try “cache”");
      expect(background()).toBe(changed);
    }
  });
}

test("the Diff demo navigates, reverts and keeps changes, and shows a patch", async () => {
  const app = await open("../App.tsx");
  await app.press("role:button[DiffView]");
  // Five changes: the import, the signature and its body, the view's
  // props, the badge's limit and the step.
  await app.waitFor("+8 −8 · Change 1 of 5");
  await app.press("label:Next change");
  await app.waitFor("+8 −8 · Change 2 of 5");
  // Reverting the import puts its old line back in the new text.
  await app.press("label:Revert change 1");
  await app.waitFor("+7 −7 · Change 2 of 4");
  expect(app.shows("Changed")).toBe(true);
  // Keeping the signature's change makes its four lines the old text's.
  await app.press("label:Keep change 1");
  await app.waitFor("+3 −3 · Change 2 of 3");
  await app.press("label:Reset");
  await app.waitFor("+8 −8 · Change 2 of 5");
  // A patch: its hunks under their headers.
  await app.press("Patch");
  await app.waitFor("@@ impl Layout {");
  // Long unwrapped lines, each on its own row, and the text size shown.
  await app.press("Long lines");
  await app.waitFor("export const value9 = 9090; // a long unwrapped filler line number 9");
  await app.waitFor("Text size 1.00× · raise the system text size: every line stays on its own row");
});

for (const layout of ["Split", "Unified"]) {
  test(`Patch search in ${layout} opens only the file containing the next match`, async () => {
    const app = await open("../App.tsx");
    await app.press("role:button[DiffView]");
    await app.waitFor("Patch");
    await app.press("Patch");
    await app.press(layout);
    await app.type("label:Find in patch", "cache");
    await app.waitFor("4 matches");
    const secondFileMatch = "text:self.cache.clear();";
    expect(app.shows("text:src/tree.rs")).toBe(true);
    expect(app.shows(secondFileMatch)).toBe(false);

    for (const position of [1, 2, 3]) {
      await app.press("label:Next match");
      await app.waitFor(`${position} of 4`);
      expect(app.shows(secondFileMatch)).toBe(false);
    }

    await app.press("text:src/layout.rs");
    await app.waitFor("@@ impl Layout {", { state: "gone" });
    await app.press("label:Next match");
    await app.waitFor("4 of 4");
    await app.waitFor(secondFileMatch);
    expect(app.shows("@@ impl Layout {")).toBe(false);

    await app.press("label:Previous match");
    await app.waitFor("3 of 4");
    await app.waitFor("@@ impl Layout {");
  });
}

test("hunk actions and Reset keep the syntax colors of unchanged code", async () => {
  const app = await open("../App.tsx");
  await app.press("role:button[DiffView]");
  await app.press("Unified");
  const color = () => app.spanStyle("text:export default Counter;").color;
  const plain = app.spanStyle("text:Counter;").color;
  await app.waitUntil(() => color() !== plain);
  const highlighted = color();
  const restoredString = () => app.spanStyle('text:/"Count: "/').color;
  await app.waitUntil(() => restoredString() !== plain);
  const stringColor = restoredString();

  for (const label of ["Revert change 1", "Keep change 1", "Reset"]) {
    await app.press(`label:${label}`);
    expect(color()).toBe(highlighted);
  }
  await app.waitUntil(() => restoredString() === stringColor);
});
