import { expect, open, test } from "nsh/test";

const caught = (texts: string[]) => texts.filter(text => text.startsWith("Caught"));

test("a sheet is closed by clearing what its lone child reads", async () => {
  const app = await open("./ClosingChild.tsx", { width: 800, height: 1200 });
  await app.press("id:show-sheet");
  await app.waitFor("Sheet Ann");
  await app.press("id:sheet-clear");
  expect(app.texts()).toEqual([]);
});

test("a popover on its way out keeps its child, and reads it again when it opens again", async () => {
  const app = await open("./ClosingChild.tsx", { width: 800, height: 1200 });
  expect(app.texts()).toContain("Popover Bob");
  await app.press("id:popover-clear");
  expect(caught(app.texts())).toEqual([]);
  expect(app.texts()).toContain("Popover Bob");
  expect(app.texts()).toContain("Released .");
  await app.press("id:popover-set");
  expect(app.texts()).toContain("Popover Cid");
  expect(app.texts()).not.toContain("Popover Bob");
  expect(app.texts()).toContain("Released Bob.");
  // Gone after its exit: the child is released once.
  await app.press("id:popover-clear");
  await app.waitFor("Released BobCid.");
  expect(app.texts()).not.toContain("Popover Cid");
  await app.press("id:popover-set");
  await app.waitFor("Popover Cid");
});

test("a popover that closes itself keeps its child until it is gone", async () => {
  const app = await open("./ClosingChild.tsx", { width: 800, height: 1200 });
  await app.press("id:own");
  await app.waitFor("Own Dee");
  await app.press("id:own");
  expect(caught(app.texts())).toEqual([]);
  expect(app.texts()).toContain("Own Dee");
  await app.press("id:own");
  expect(caught(app.texts())).toEqual([]);
  expect(app.texts()).toContain("Own Dee");
});

test("a popover opened again on its way out keeps a child that read nothing new", async () => {
  const app = await open("./ClosingChild.tsx", { width: 800, height: 1200 });
  expect(app.texts()).toContain("Made 1");
  await app.press("id:kept");
  await app.press("id:kept");
  expect(app.texts()).toContain("Made 1");
});
