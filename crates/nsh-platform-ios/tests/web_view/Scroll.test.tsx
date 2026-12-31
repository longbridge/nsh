// Run with --target ios: a page that is not scrollable goes as far as its own
// script scrolls it, to its end above the home indicator, as a scrollable one
// does.
import { type App, expect, open, test } from "nsh/test";

/** How far the page is scrolled up, as it says. */
function up(app: App): number {
  const said = app.texts().find((text) => text.startsWith("up ")) ?? "up ";
  return Number(said.slice(3)) || 0;
}

async function scrollToEnd(scrollable: boolean): Promise<number> {
  const app = await open("./Scroll.tsx");
  if (scrollable) await app.press("id:scrollable");
  // WebKit's first page in a process that just started can take a while.
  await app.waitFor("text:up 0", { timeout: 30_000 });
  await app.press("id:end");
  await app.waitUntil(() => up(app) > 0);
  // Where it comes to rest.
  await app.wait(1000);
  return up(app);
}

test("a page that is not scrollable scrolls by script as far as a scrollable one", async () => {
  const end = await scrollToEnd(true);
  expect(end).toBeGreaterThan(1000);
  expect(await scrollToEnd(false)).toBe(end);
}, 90_000);
