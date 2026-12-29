// `RichEditor`'s `details` blocks: the caret in a summary, drawn beside the
// marker, and where it goes when the block holding it closes.
import { type App, expect, open, test } from "nsh/test";

const openEditor = () => open("./fixtures/rich-editor-details.tsx");

const selection = (app: App) => app.texts().find((t) => t.startsWith("sel "));

/** The caret's middle, where it stands between two characters. */
function caretX(app: App): number {
  const caret = app.layout("id:rich-editor-caret");
  expect(caret).not.toBeNull();
  return caret!.x + caret!.width / 2;
}

/** The caret at the end of `line`'s text, and the selection there. */
async function endOf(app: App, line: string) {
  await app.press(`text:${line}`);
  await app.keyboard.press("end");
  await app.wait(100);
  return { x: caretX(app), selection: selection(app) };
}

test("the caret in a summary is drawn on its text, after the marker", async () => {
  const app = await openEditor();
  await app.waitFor("text:Last summary");
  await app.press("text:Last summary");
  await app.keyboard.press("home");
  await app.wait(100);
  expect(Math.abs(caretX(app) - app.layout("text:Last summary")!.x)).toBeLessThanOrEqual(1);
});

test("closing the block around the caret draws it at the end of the summary", async () => {
  const app = await openEditor();
  await app.waitFor("text:Last body text");
  const summaryEnd = await endOf(app, "Last summary");
  await endOf(app, "Last body text");
  await app.press("role:button[Last summary]");
  await app.waitFor("text:Last body text", { state: "gone" });
  await app.wait(100);
  expect(selection(app)).toBe(summaryEnd.selection);
  expect(caretX(app)).toBe(summaryEnd.x);
});

test("closing an outer block from its content draws the caret at the end of its summary", async () => {
  const app = await openEditor();
  await app.waitFor("text:Outer body text");
  const summaryEnd = await endOf(app, "Outer summary");
  await endOf(app, "Outer body text");
  await app.press("role:button[Outer summary]");
  await app.waitFor("text:Outer body text", { state: "gone" });
  await app.wait(100);
  expect(selection(app)).toBe(summaryEnd.selection);
  expect(caretX(app)).toBe(summaryEnd.x);
});

test("markdown details keep initial open state across view toggles, reimport, and TextView", async () => {
  const app = await open("./fixtures/rich-editor-details-markdown.tsx");
  await app.waitFor("text:Build logs");
  expect(app.shows("text:Build succeeded")).toBe(false);

  // Expanding in the view reveals the list without changing the document's initial `open`.
  await app.press("role:button[Build logs]");
  await app.waitFor("text:Build succeeded");
  await app.press("text:Export");
  await app.waitFor("text:md head=<details> body=true");

  // Reimporting the exported Markdown into a fresh RichEditor starts closed and toggles cleanly.
  await app.press("text:Reimported");
  await app.waitFor("text:Build logs");
  await app.waitFor("text:Build succeeded", { state: "gone" });
  await app.press("role:button[Build logs]");
  await app.waitFor("text:Build succeeded");
  await app.press("role:button[Build logs]");
  await app.waitFor("text:Build succeeded", { state: "gone" });

  // Rendering the same Markdown in TextView starts closed and toggles cleanly.
  await app.press("text:Preview");
  await app.waitFor("text:Build logs");
  await app.waitFor("text:Build succeeded", { state: "gone" });
  await app.press("text:Build logs");
  await app.waitFor("text:Build succeeded");
  await app.press("text:Build logs");
  await app.waitFor("text:Build succeeded", { state: "gone" });
});
