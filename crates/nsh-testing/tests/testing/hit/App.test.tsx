import { expect, open, test } from "nsh/test";

test("a press explains a match beyond the viewport or inside a clip", async () => {
  const app = await open("./Clipped.tsx", { platform: "windows", width: 320, height: 480 });
  const press = () => app.press("label:Increase depth");
  await expect(press).rejects.toMatchObject({ code: "ERR_NSH_TEST_NOT_FOUND" });
  await expect(press).rejects.toThrow("outside the viewport");
  await expect(press).rejects.toThrow("x=400 y=0 width=60 height=36");
  await expect(press).rejects.toThrow("viewport width=320 height=480");
  await expect(() => app.press("text:+")).rejects.toThrow("outside the viewport");
  await expect(() => app.longPress("text:+")).rejects.toThrow("outside the viewport");
  await expect(() => app.press("Dead")).rejects.toThrow("no pressable view matches `Dead`; on screen: []");
  await expect(() => app.press("id:hold")).rejects.toThrow("no pressable view matches `id:hold`; on screen: []");
  await expect(() => app.longPress("id:hold")).rejects.toThrow("outside the viewport");
  await expect(() => app.press("id:select")).rejects.toThrow("outside the viewport");
  await expect(() => app.press("id:locked")).rejects.toThrow("no pressable view matches `id:locked`; on screen: []");
  await expect(() => app.press("Dead", { button: "middle" })).rejects.toThrow("outside the viewport");
  await expect(() => app.press("id:more", { button: "middle" })).rejects.toThrow("clipped by `id:tools`");
  await expect(() => app.press("id:tools >> id:more")).rejects.toThrow("clipped by `id:tools`");
  await expect(() => app.press("label:Typo")).rejects.toThrow(
    "no pressable view matches `label:Typo`; on screen: []",
  );
  const wide = await open("./Clipped.tsx", { platform: "windows", width: 640, height: 480 });
  await wide.press("label:Increase depth");
  await wide.press("id:select");
  await expect(() => wide.press("id:locked")).rejects.toThrow("disabled");
});

test("a press reaches a button nothing covers", async () => {
  const app = await open("./App.tsx");
  await app.press("Resume");
  expect(app.shows("Pressed: resume")).toBe(true);
});

test("a press on a covered button fails as a finger would miss it", async () => {
  const app = await open("./App.tsx");
  await expect(() => app.press("Covered")).rejects.toMatchObject({ code: "ERR_NSH_TEST_COVERED" });
  expect(app.shows("Pressed: none")).toBe(true);
});

test("the mouse's other buttons fail on a covered view as a press does", async () => {
  const app = await open("./App.tsx", { platform: "macos" });
  await expect(() => app.press("Covered", { button: "middle" })).rejects.toMatchObject({
    code: "ERR_NSH_TEST_COVERED",
  });
  await expect(() =>
    app.press("Press target", { button: "middle", position: { x: 4, y: 4 } }),
  ).rejects.toMatchObject({ code: "ERR_NSH_TEST_COVERED" });
  await app.press("Resume", { button: "middle" });
});

test("a press reaches a button under what a clip path cuts away", async () => {
  const app = await open("./App.tsx");
  await app.press("Through");
  expect(app.shows("Pressed: through")).toBe(true);
});

test("a press goes through the hole of an evenodd clip path and nowhere else", async () => {
  const app = await open("./App.tsx");
  await app.press("Hole");
  expect(app.shows("Pressed: hole")).toBe(true);
  await expect(() => app.press("Solid")).rejects.toMatchObject({ code: "ERR_NSH_TEST_COVERED" });
});

test("a press at a position reaches the part of a view nothing covers", async () => {
  const app = await open("./App.tsx");
  await expect(() => app.press("Wide")).rejects.toMatchObject({ code: "ERR_NSH_TEST_COVERED" });
  await app.press("Wide", { position: { x: 10, y: 10 } });
  expect(app.shows("Pressed: edge at 10 10 in 20 400")).toBe(true);
});

test("a view nothing presses is not found", async () => {
  const app = await open("./App.tsx");
  await expect(() => app.press("Unbound")).rejects.toMatchObject({ code: "ERR_NSH_TEST_NOT_FOUND" });
});

test("a pressable cover fails a press instead of passing it through", async () => {
  const app = await open("./App.tsx");
  await expect(() => app.press("Press target")).rejects.toMatchObject({ code: "ERR_NSH_TEST_COVERED" });
  await expect(() => app.press("Press target", { position: { x: 10, y: 10 } })).rejects.toMatchObject({
    code: "ERR_NSH_TEST_COVERED",
  });
  expect(app.shows("Pressed: none")).toBe(true);
});

test("a touch-listening cover fails a press instead of passing it through", async () => {
  const app = await open("./App.tsx");
  await expect(() => app.press("Touch target")).rejects.toMatchObject({ code: "ERR_NSH_TEST_COVERED" });
  expect(app.shows("Pressed: none")).toBe(true);
});

test("a press reaches a target through a child drawn over it", async () => {
  const app = await open("./App.tsx", { platform: "macos" });
  await app.press("Nested target");
  expect(app.shows("Pressed: nested target")).toBe(true);
  await app.press("Nested target", { button: "middle" });
  expect(app.shows("Pressed: nested click")).toBe(true);
});

test("a hit layer still routes a press into a pointer-events-none target", async () => {
  const app = await open("./App.tsx");
  await app.press("Layer target");
  expect(app.shows("Pressed: hit layer")).toBe(true);
});

test("the hit slop of a view on top takes a press, as its bounds do", async () => {
  const app = await open("./App.tsx");
  await expect(() => app.press("id:row")).rejects.toMatchObject({ code: "ERR_NSH_TEST_COVERED" });
  await app.press("id:slop", { position: { x: 60, y: -14 } });
  expect(app.shows("Pressed: slop at 60 -14")).toBe(true);
  // Beside the slop, the row takes it.
  await app.press("id:row", { position: { x: 60, y: 2 } });
  expect(app.shows("Pressed: row")).toBe(true);
});
