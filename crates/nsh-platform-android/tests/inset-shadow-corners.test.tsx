// Run with --target android: an inset shadow follows the borders' inner edge around the corners (`Decor.paddingShape`).
// It was rounded by the box's own radius, so the background showed between the border and the shadow.
import { expect, open, test } from "nsh/test";
import { middles } from "./pixels";

const RED = [255, 0, 0], BLUE = [0, 0, 255];

test("an inset shadow meets the border in the corners", async () => {
  const app = await open("./InsetShadowCorners.tsx");
  await app.wait(300);
  const [ring, blurred, uneven, bare] = await middles(app, ["ring-edge", "blurred-edge", "uneven-edge", "bare-edge"]);
  expect(ring).toEqual(RED);
  expect(blurred).toEqual(RED);
  expect(uneven).toEqual(RED);
  expect(bare).toEqual(RED);
});

test("its own corners are the border's less its spread", async () => {
  const app = await open("./InsetShadowCorners.tsx");
  await app.wait(300);
  expect(await middles(app, ["ring-inside", "bare-inside"])).toEqual([BLUE, BLUE]);
});
