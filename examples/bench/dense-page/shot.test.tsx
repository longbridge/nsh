import { open, test } from "nsh/test";

test(
  "dense page shot",
  async () => {
    const app = await open("./App.tsx", { width: 1800, height: 1050 });
    await app.waitFor("Open");
    await app.press("id:open");
    await app.waitFor("Name 0-0");
    await app.wait(1_000);
    await app.screenshot(`/Users/jason/.noop/work/T-J0337-shots/${process.env.SHOT ?? "atlas"}.png`);
  },
  60_000,
);
