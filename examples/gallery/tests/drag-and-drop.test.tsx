// The Drag and drop demo: a bot dragged into another category moves
// there, one dropped back on its own category (which refuses it) stays,
// Escape cancels a drag in flight, a click still selects, and a category
// dragged onto the lower half of another moves after it.
import { beforeEach, expect, open, test } from "nsh/test";
import type { App } from "nsh/test";

let app: App;
beforeEach(async () => {
  app = await open("../App.tsx", { platform: "macos", width: 1200, height: 800, storage: { lastDemo: "Drag and drop" } });
  await app.waitFor("id:bot-scout");
});

test("a bot dropped on another category moves there", async () => {
  await app.drag("id:bot-scout", "id:category-Research");
  await app.waitFor("Scout moved to Research");
  await app.waitFor("RESEARCH · 3");
  await app.waitFor("SUPPORT · 1");
});

test("a category that refuses the bot takes nothing", async () => {
  // Support holds Scout already: its `canDrop` refuses it. Relay's row is
  // in Support, far enough from Scout's to be a drag on every target.
  await app.drag("id:bot-scout", "id:bot-relay");
  await app.waitFor("Scout stayed");
  expect(app.shows("SUPPORT · 2")).toBe(true);
});

test("Escape cancels a drag in flight", async () => {
  await app.dragAndHold("id:bot-scout", "id:category-Archive");
  await app.keyboard.press("escape");
  await app.waitFor("Scout stayed");
  await app.drop();
  expect(app.shows("ARCHIVE · 1")).toBe(true);
});

test("a click on a bot selects it and drags nothing", async () => {
  await app.press("label:Scout");
  await app.waitFor("Scout selected");
});

test("a category dropped on the lower half of another moves after it", async () => {
  const target = app.layout("id:category-Archive")!;
  const source = app.layout("id:header-Support")!;
  const by = {
    x: target.x + target.width / 2 - (source.x + source.width / 2),
    y: target.y + target.height * 0.8 - (source.y + source.height / 2),
  };
  await app.drag("id:header-Support", by);
  await app.waitFor("Support moved after Archive");
});
