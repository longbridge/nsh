import { expect, open, test } from "nsh/test";

test("singlePress activates a leaf on single press and re-press, once per double press", async () => {
  const app = await open("./App.tsx", { platform: "macos", clock: {} });
  await app.waitFor("text:mode:singlePress");

  await app.press("role:treeitem[lib.rs]");
  await app.waitFor("text:log:select=src/lib.rs action=src/lib.rs");

  // Re-clicking the already-selected leaf still activates without duplicating select=.
  await app.wait(600);
  await app.press("role:treeitem[lib.rs]");
  await app.waitFor("text:log:select=src/lib.rs action=src/lib.rs action=src/lib.rs");

  // A rapid double press on a leaf fires onAction only once.
  await app.wait(600);
  await app.press("role:treeitem[README.md]");
  await app.press("role:treeitem[README.md]");
  await app.wait(50);
  expect(
    app.shows(
      "text:log:select=src/lib.rs action=src/lib.rs action=src/lib.rs select=README.md action=README.md",
    ),
  ).toBe(true);
});

test("singlePress leaves folders expanding on click and arrow keys selection-only", async () => {
  const app = await open("./App.tsx", { platform: "macos", clock: {} });
  await app.waitFor("text:mode:singlePress");

  // Single press on populated or empty expandable folders only expands/collapses.
  await app.press("role:treeitem[src]");
  await app.waitFor("text:expanded:");
  expect(app.shows("action=src")).toBe(false);

  await app.wait(600);
  await app.press("role:treeitem[lazy]");
  await app.waitFor("text:expanded:lazy");
  expect(app.shows("action=lazy")).toBe(false);

  // Disabled leaf never selects or activates.
  let disabledThrew = false;
  try {
    await app.press("role:treeitem[locked.md]");
  } catch {
    disabledThrew = true;
  }
  expect(disabledThrew).toBe(true);

  // Arrow keys only move selection; Return activates a leaf and toggles a folder.
  await app.press("role:treeitem[src]");
  await app.waitFor("role:treeitem[lib.rs]");
  await app.keyboard.press("down");
  await app.waitFor("text:selected:src/lib.rs");
  expect(app.shows("action=src/lib.rs")).toBe(false);
  await app.keyboard.press("enter");
  await app.waitFor(
    "text:log:select=src collapse=src select=lazy expand=lazy select=src expand=src select=src/lib.rs action=src/lib.rs",
  );

  // Return on a folder collapses it instead of acting.
  await app.keyboard.press("up");
  await app.waitFor("text:selected:src");
  await app.keyboard.press("enter");
  await app.waitFor(
    "text:log:select=src collapse=src select=lazy expand=lazy select=src expand=src select=src/lib.rs action=src/lib.rs select=src collapse=src",
  );
  expect(app.shows("action=src")).toBe(false);
});

test("doublePress default behavior ignores single press on leaves", async () => {
  const app = await open("./App.tsx", { platform: "macos", clock: {} });
  await app.waitFor("text:mode:singlePress");
  await app.press("id:toggle-mode");
  await app.waitFor("text:mode:doublePress");

  await app.press("role:treeitem[lib.rs]");
  await app.wait(50);
  expect(app.shows("text:selected:src/lib.rs")).toBe(true);
  expect(app.shows("action=")).toBe(false);
});
