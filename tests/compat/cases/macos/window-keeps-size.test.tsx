// Run with --target macos. A window the app opens lays out at the size the
// test opens the app at, on a display smaller than it too, where AppKit
// shrinks a window as it shows it.
import { expect, open, test } from "nsh/test";

test("a window of the app's own keeps the size of the test on a smaller display", async () => {
  const launch = async (width: number, height: number) => {
    const app = await open("./WindowKeepsSize.tsx", { platform: "macos", width, height });
    const room = () => app.texts().find((t) => /^room: [1-9]\d* x [1-9]\d*$/.test(t));
    await app.waitUntil(() => !!room());
    // AppKit fits the window as it shows it, a layout after the first.
    await app.wait(500);
    const { width: w, height: h } = app.layout("id:page")!;
    return { size: [w, h], room: room()!.slice(6).split(" x ").map(Number) };
  };
  const { room } = await launch(600, 400);
  const larger = [room[0]! + 60, room[1]! + 60];
  expect((await launch(larger[0]!, larger[1]!)).size).toEqual(larger);
}, 60000);
