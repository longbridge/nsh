import { expect, open, test } from "nsh/test";

test("the thumb, a press and a drag follow the local direction of a color slider", async () => {
  const app = await open("./App.tsx", { platform: "macos" });
  const x = () => app.layout("label:Red")!.x - app.layout("id:red")!.x;
  expect(x()).toBe(40);
  await app.press("Flip");
  expect(x()).toBe(160);
  await app.touch([{ id: 1, actions: [
    { type: "down", target: "id:red", position: { x: 40, y: 10 } },
    { type: "up" },
  ] }]);
  expect(app.texts()).toContain("Ends #cc0000");
  await app.drag("label:Red", { x: 250, y: 0 });
  expect(app.texts()).toContain("Ends #cc0000, #000000");
  await app.press("Flip");
  expect(x()).toBe(0);
  expect(app.texts()).toContain("Ends #cc0000, #000000");
});

test("a vertical color slider still increases to the top and with Right", async () => {
  const app = await open("./App.tsx", { platform: "macos" });
  await app.press("Flip");
  await app.keyboard.press("tab");
  await app.keyboard.press("tab");
  await app.keyboard.press("right");
  expect(app.texts()).toContain("Ends #340000");
  await app.drag("label:Vertical", { x: 0, y: -250 });
  expect(app.texts()).toContain("Ends #340000, #ff0000");
});

test("a color slider stays under the pointer after a direction change during a drag", async () => {
  const app = await open("./FlipDuringDrag.tsx", { platform: "macos" });
  const x = () => app.layout("label:Red")!.x - app.layout("id:red")!.x;
  await app.touch([{ id: 1, actions: [{ type: "down", target: "id:red", position: { x: 40, y: 10 } }] }]);
  expect(x()).toBe(160);
  await app.touch([{ id: 1, actions: [{ type: "move", position: { x: 80, y: 10 } }] }]);
  expect(x()).toBe(80);
  await app.touch([{ id: 1, actions: [{ type: "up" }] }]);
  expect(app.texts()).toContain("Ends 1 #990000");
});
