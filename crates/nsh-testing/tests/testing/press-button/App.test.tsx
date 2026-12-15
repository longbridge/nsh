import { expect, open, test } from "nsh/test";

test("a middle press is a mouse button's release, not a press", async () => {
  const app = await open("./App.tsx", { platform: "windows" });
  await app.press("id:tab", { button: "middle" });
  expect(app.shows("Heard: middle 60 20")).toBe(true);
  expect(app.shows("Outer: middle")).toBe(true);
  expect(app.shows("Pressed: 0")).toBe(true);
});

test("it lands at a position in the view", async () => {
  const app = await open("./App.tsx", { platform: "linux" });
  await app.press("id:tab", { button: "forward", position: { x: 4, y: 6 } });
  expect(app.shows("Heard: forward 4 6")).toBe(true);
  expect(app.shows("Pressed: 0")).toBe(true);
});

test("the primary button is a plain press", async () => {
  const app = await open("./App.tsx", { platform: "windows" });
  await app.press("id:tab", { button: "primary" });
  expect(app.shows("Pressed: 1")).toBe(true);
});

test("the back button goes back, as in browsers", async () => {
  for (const platform of ["macos", "windows", "linux"]) {
    const app = await open("./App.tsx", { platform });
    await app.press("id:tab", { button: "back" });
    expect(app.shows("Heard: back 60 20")).toBe(true);
    expect(app.shows("Backs: 1")).toBe(true);
  }
});

test("the forward button does not", async () => {
  const app = await open("./App.tsx", { platform: "windows" });
  await app.press("id:tab", { button: "forward" });
  expect(app.shows("Heard: forward 60 20")).toBe(true);
  expect(app.shows("Backs: 0")).toBe(true);
});

test("a phone has no mouse", async () => {
  const app = await open("./App.tsx", { platform: "ios" });
  await expect(() => app.press("id:tab", { button: "middle" })).rejects.toThrow("no mouse");
});
