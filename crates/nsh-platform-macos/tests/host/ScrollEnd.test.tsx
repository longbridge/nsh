// `onScroll` tells of the offset a scroll ends at before the event that ends
// it, also where `scrollEventThrottle` holds it back until then.
import { open, test } from "nsh/test";

test("a scroll tells where it ends before it ends", async () => {
  const app = await open("./ScrollEnd.tsx", { width: 480, height: 400 });
  for (const page of ["every", "few"]) {
    await app.press(`id:${page} to`);
    await app.waitFor(`text:/^${page}: end/`);
    await app.scroll(`id:${page}`, 100);
    await app.waitFor(`text:${page}: end lift end`);
  }
});
