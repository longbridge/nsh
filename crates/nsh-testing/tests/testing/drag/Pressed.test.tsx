import { expect, open, test } from "nsh/test";

test("activeStyle activates on ordinary and pressable views during dragAndHold and clears on drop", async () => {
  const app = await open("./Pressed.tsx");

  expect(app.viewStyle("id:plain")!.backgroundColor).toBe("#112233ff");
  await app.dragAndHold("id:plain", { x: 0, y: 0 }, { hold: 0 });
  try {
    expect(app.viewStyle("id:plain")!.backgroundColor).toBe("#aa2233ff");
  } finally {
    await app.drop();
  }
  expect(app.viewStyle("id:plain")!.backgroundColor).toBe("#112233ff");

  // Nested ancestors tracking PRESSED activate and clear together.
  await app.dragAndHold("id:button", { x: 0, y: 0 }, { hold: 0 });
  try {
    expect(app.viewStyle("id:button")!.backgroundColor).toBe("#aa2233ff");
    expect(app.viewStyle("id:parent")!.backgroundColor).toBe("#bb3344ff");
  } finally {
    await app.drop();
  }
  expect(app.viewStyle("id:button")!.backgroundColor).toBe("#112233ff");
  expect(app.viewStyle("id:parent")!.backgroundColor).toBe("#223344ff");
  expect(app.texts()).toContain("presses=1 longs=0 responder=0 startResponder=0");
});

test("activeStyle clears when a drag moves past press slop", async () => {
  const app = await open("./Pressed.tsx");

  await app.dragAndHold("id:plain", { x: 24, y: 0 }, { hold: 0 });
  try {
    expect(app.viewStyle("id:plain")!.backgroundColor).toBe("#112233ff");
  } finally {
    await app.drop();
  }

  await app.dragAndHold("id:button", { x: 24, y: 0 }, { hold: 0 });
  try {
    expect(app.viewStyle("id:button")!.backgroundColor).toBe("#112233ff");
    expect(app.viewStyle("id:parent")!.backgroundColor).toBe("#223344ff");
  } finally {
    await app.drop();
  }
  expect(app.texts()).toContain("presses=0 longs=0 responder=0 startResponder=0");
});

test("activeStyle clears on move-responder takeover and stays on stationary holds", async () => {
  const app = await open("./Pressed.tsx");

  // A stationary hold must not emit a synthetic move or trigger onMoveShouldSetResponder.
  await app.dragAndHold("id:move-child", { x: 0, y: 0 }, { hold: 0 });
  try {
    expect(app.viewStyle("id:move-child")!.backgroundColor).toBe("#aa2233ff");
  } finally {
    await app.drop();
  }
  expect(app.viewStyle("id:move-child")!.backgroundColor).toBe("#112233ff");
  expect(app.texts()).toContain("presses=1 longs=0 responder=0 startResponder=0");

  // Move stays within PRESS_SLOP (10pt) so cancellation comes from the responder grant.
  await app.dragAndHold("id:move-child", { x: 4, y: 0 }, { hold: 0 });
  try {
    expect(app.viewStyle("id:move-child")!.backgroundColor).toBe("#112233ff");
  } finally {
    await app.drop();
  }
  expect(app.texts()).toContain("presses=1 longs=0 responder=1 startResponder=0");

  // A grant on TouchStart does not cancel an inner view's activeStyle during a stationary hold.
  await app.dragAndHold("id:start-child", { x: 0, y: 0 }, { hold: 0 });
  try {
    expect(app.viewStyle("id:start-child")!.backgroundColor).toBe("#aa2233ff");
  } finally {
    await app.drop();
  }
  expect(app.viewStyle("id:start-child")!.backgroundColor).toBe("#112233ff");
});

test("pressed state preserves hover, text span activeStyle, and cleans up on removal", async () => {
  const app = await open("./Pressed.tsx", { platform: "macos" });

  await app.hover("id:hover-press");
  expect(app.viewStyle("id:hover-press")!.backgroundColor).toBe("#334455ff");

  await app.dragAndHold("id:hover-press", { x: 0, y: 0 }, { hold: 0 });
  try {
    expect(app.viewStyle("id:hover-press")!.backgroundColor).toBe("#aa2233ff");
  } finally {
    await app.drop();
  }
  expect(app.viewStyle("id:hover-press")!.backgroundColor).toBe("#334455ff");

  // Text span activeStyle continues to work via press events.
  await app.dragAndHold("text:Tap span", { x: 0, y: 0 }, { hold: 0 });
  try {
    expect(app.spanStyle("id:span-link").color).toBe("#aa2233ff");
  } finally {
    await app.drop();
  }
  expect(app.spanStyle("id:span-link").color).toBe("#112233ff");

  // Removing a pressed view while held clears pressed state and cancels its
  // press and long-press deadline even before drop.
  await app.dragAndHold("id:removable", { x: 0, y: 0 }, { hold: 0 });
  try {
    expect(app.viewStyle("id:removable")!.backgroundColor).toBe("#aa2233ff");
    await app.press("id:toggle-remove");
    expect(app.viewStyle("id:removable")).toBeNull();
    await app.wait(120);
  } finally {
    await app.drop();
  }
  await app.press("id:toggle-remove");
  expect(app.viewStyle("id:removable")!.backgroundColor).toBe("#112233ff");
  expect(app.texts()).toContain("presses=1 longs=0 responder=0 startResponder=0");
});
