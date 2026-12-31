// The shared `Segmented` in a row too narrow for its labels: they keep
// their width and the control scrolls, instead of running into each other.
import { expect, open, test } from "nsh/test";

const fixture = "./fixtures/segmented-narrow.tsx";
const words = ["Markdown", "HTML", "Extensions", "Side by side", "Selection", "Find"];

for (const platform of ["ios", "macos"] as const) {
  test(`labels that do not fit keep their width and the control scrolls (${platform})`, async () => {
    const app = await open(fixture, { platform, width: 320, height: 400, clock: {} });
    let end = 0;
    for (const word of words) {
      const segment = app.layout(`role:tab[${word}]`)!;
      const label = app.layout(`text:${word} >> nth=0`)!;
      // Its padding and border on both sides, so neither the next label nor the thumb's edge is close.
      expect(label.x - segment.x).toBeGreaterThanOrEqual(8);
      expect(segment.x + segment.width - label.x - label.width).toBeGreaterThanOrEqual(8);
      expect(segment.x).toBeGreaterThanOrEqual(end);
      end = segment.x + segment.width;
    }
    expect(end).toBeGreaterThan(320);

    // A segment pressed comes into full view, inside the track's padding: the page's 16 and the track's 2.
    const cut = words.find((word) => app.layout(`role:tab[${word}]`)!.x + app.layout(`role:tab[${word}]`)!.width > 302)!;
    for (const word of [cut, "Find", "Markdown"]) {
      await app.press(`role:tab[${word}]`);
      await app.waitFor(`Picked ${word}`);
      await app.wait(600);
      const shown = app.layout(`role:tab[${word}]`)!;
      expect(shown.x).toBeGreaterThanOrEqual(18);
      expect(shown.x + shown.width).toBeLessThanOrEqual(302);
      expect(shown.clipped).toBe(false);
    }
  });
}

test("labels that fit share the row equally", async () => {
  const app = await open(fixture, { platform: "ios", width: 320, height: 400, clock: {} });
  const [one, two, three] = ["One", "Two", "Three"].map((word) => app.layout(`role:tab[${word}]`)!);
  expect(Math.abs(one.width - two.width)).toBeLessThanOrEqual(1);
  expect(Math.abs(two.width - three.width)).toBeLessThanOrEqual(1);
  // The track is as wide as the row (320 less the page's padding), its own padding inside.
  expect(one.x).toBe(18);
  expect(three.x + three.width).toBe(302);
});
