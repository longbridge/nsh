import { open, test } from "nsh/test";

const DIR = "/Users/jason/.noop/work/T-J0214-logs/";
test(
  "leaf check",
  async () => {
    const app = await open("./App.tsx", { width: 600, height: 560 });
    await app.waitFor("Tap me");
    await app.waitFor("Line 0");
    await app.waitFor("Selectable second line");
    await app.wait(500);
    await app.window("main").screenshot(DIR + "check-1.png");
    await app.press("Tap me");
    await app.waitFor("pressed 1");
    await app.scroll("id:list", 200);
    await app.wait(500);
    await app.drag("Selectable first line of text", { x: 120, y: 30 });
    await app.wait(500);
    await app.window("main").screenshot(DIR + "check-2.png");
  },
  60_000,
);
