// Run with --target android. A view that a translation moves out of its
// parent takes touches where it shows: the thumb of a slider, higher than the
// track, only took those on its lower half. The upper one's went to what is
// under the slider.
import { expect, open, test } from "nsh/test";

test("a thumb higher than its track is pressed all over", async () => {
  const app = await open("./SliderThumb.tsx");
  await app.waitFor("value=50 under=0");
  for (const part of ["id:upper", "id:lower"]) {
    await app.drag(part, { x: 0, y: 0 });
    await app.wait(300);
    expect(app.shows("value=50 under=0")).toBe(true);
  }
  await app.drag("id:upper", { x: 40, y: 0 });
  await app.waitFor("value=70 under=0");
});
