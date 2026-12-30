// Run with --target android. A page's `transitionShader` ended while libnsh
// held the lock of its frame: a shader view on the page gave its window back
// as the page went, waited for that lock, and the app never answered again.
import { open, test } from "nsh/test";

test("a page with a shader view goes through its transition shader", async () => {
  const app = await open("./NavShader.tsx");
  await app.press("text:Open");
  await app.waitFor("text:heard:comes,there");
  await app.press("text:Pop");
  await app.waitFor("text:heard:comes,there,goes,gone");
});
