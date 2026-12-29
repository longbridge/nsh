// Run with --target android: a search field in a page's header goes on being typed in as a button appears beside it.
import { open, test } from "nsh/test";

test("a header's search field keeps the focus as a button appears beside it", async () => {
  const app = await open("./HeaderUpdates.tsx");
  await app.type("id:search", "a");
  await app.waitFor("Clear");
  await app.waitFor("query=a focused=true blurs=0");
  await app.type("id:search", "b");
  await app.waitFor("query=ab focused=true blurs=0");
});
