// What makes room for the keyboard goes where the keyboard goes, once. UIKit
// ends a movement early when another takes its place (a rising one as the
// field gives the focus up and, in the simulator, the first one of a process
// as it starts): taken for the keyboard at rest, that sent the app's content
// down at once instead of with the keyboard, or down and up again. From iOS
// 26 on. A simulator with a hardware keyboard attached shows no software
// keyboard: then the tests have nothing to see and fail.
import { open, test } from "nsh/test";

test("the first keyboard of a process moves up once", async () => {
  const app = await open("./OneMove.tsx");
  await app.drag("id:field", { x: 0, y: 0 });
  await app.wait(1200);
  await app.waitFor("text:heard:up:moves");
});

test("a keyboard sent back as it rises moves down", async () => {
  const app = await open("./OneMove.tsx");
  await app.drag("id:brief", { x: 0, y: 0 });
  await app.wait(1500);
  await app.waitFor("text:heard:up:moves down:moves");
});
