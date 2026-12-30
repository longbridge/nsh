import { expect, open, test } from "nsh/test";

// A test's press scrolls a target near its list's edge towards the middle
// first, unless the list is already at that end: on the web the wheel would
// only take the mouse to the list's middle, off the row, and the button the
// row shows would be gone before the press.
const lists = {
  "a list": {},
  "an inverted list": { inverted: true },
  "a horizontal list": { horizontal: true },
  "a right-to-left list": { horizontal: true, rtl: true },
};

for (const [name, params] of Object.entries(lists)) {
  for (const end of [false, true]) {
    test(`${name} at its ${end ? "end" : "start"}: a press reaches the button its hovered row shows`, async () => {
      const row = end ? 29 : 0;
      const app = await open("./App.tsx", {
        platform: "macos",
        width: 400,
        height: 300,
        host: { params: { ...params, end } },
      });
      await app.hover(`id:row-${row}`);
      await app.press("label:Reply");
      expect(app.shows(`text:Pressed: row ${row}`)).toBe(true);
    });
  }
}
