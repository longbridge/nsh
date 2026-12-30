// Run with `nsh test crates/nsh-platform-ios/tests/selection --target ios`: a finger that drags an end of a selection
// to the edge of the scroll view around it, and rests there, scrolls it.
import { expect, open, test } from "nsh/test";
import type { App } from "nsh/test";

const shown = (app: App, label: string) => app.texts().find((t) => t.startsWith(`${label}: `))!.slice(label.length + 2);
const offset = (app: App) => Number(shown(app, "Offset"));
const selection = (app: App): { lines: string[]; dragging?: boolean } => JSON.parse(shown(app, "Selection"));

/** Selects the word `line`, whose handles then lie over it (the end's in front). */
async function select(app: App, line: string) {
  await app.longPress(`id:${line}`);
  await app.waitUntil(() => shown(app, "Selection") !== "none" && selection(app).lines[0] === line);
}

/** From the middle of `id` to `y` of the page. */
function to(app: App, id: string, y: number) {
  const page = app.layout("id:page")!, from = app.layout(`id:${id}`)!;
  return { x: 0, y: page.y + y - (from.y + from.height / 2) };
}

/** Lifts the finger; the content stays where it is from then on. */
async function stops(app: App) {
  await app.drop();
  await app.waitUntil(() => selection(app).dragging === false);
  const at = offset(app);
  await app.wait(300);
  expect(offset(app)).toBe(at);
}

test("a handle held at the bottom edge scrolls on and extends the selection past what was in sight", async () => {
  const app = await open("./HandleScroll.tsx");
  await select(app, "line3");
  await app.dragAndHold("id:line3", to(app, "line3", 390));
  try {
    await app.waitUntil(() => offset(app) > 600);
    await app.waitUntil(() => selection(app).lines.length > 25);
  } finally {
    await stops(app);
  }
  expect(selection(app).lines[0]).toBe("line3");
});

test("a handle dragged past the other one, up to the top edge, scrolls back", async () => {
  const app = await open("./HandleScroll.tsx");
  await app.scroll("id:page", 900);
  await app.waitUntil(() => offset(app) > 800);
  await select(app, "line36");
  await app.dragAndHold("id:line36", to(app, "line36", 4));
  try {
    await app.waitUntil(() => offset(app) === 0);
    await app.waitUntil(() => selection(app).lines.includes("line1"));
  } finally {
    await stops(app);
  }
});

test("a long press dragged on to the edge scrolls too", async () => {
  const app = await open("./HandleScroll.tsx");
  await app.dragAndHold("id:line3", to(app, "line3", 390), { hold: 800 });
  try {
    await app.waitUntil(() => offset(app) > 600 && selection(app).lines.length > 25);
  } finally {
    await stops(app);
  }
});
