// Run by run.py, which does to the device what each `DEVICE` line says.
import { expect, open, test, type App } from "nsh/test";

type Player = { state: string; at: number };

function read(app: App): { player: Player; next: Player } {
  const [state, at, nextState, nextAt] = app.texts().at(-1)!.split(" ");
  return { player: { state, at: Number(at) }, next: { state: nextState, at: Number(nextAt) } };
}

/** Has run.py change the device, and waits until it has. */
async function device(app: App, change: string) {
  console.log(`DEVICE ${change}`);
  await app.wait(1500);
}

/** The app, on a device without a call or a refusal that an earlier test left. */
async function start(): Promise<App> {
  const app = await open("./App.tsx");
  await device(app, "reset");
  return app;
}

/** The player is paused and stays where it is. */
async function staysPaused(app: App) {
  await app.wait(500);
  const before = read(app).player;
  await app.wait(1000);
  expect(read(app).player).toEqual({ state: "paused", at: before.at });
}

test("a player refused the audio focus stays paused until it is played again", async () => {
  const app = await start();
  await device(app, "refuse");
  await app.press("Play");
  await staysPaused(app);
  await device(app, "allow");
  await staysPaused(app);
  await app.press("Play");
  await app.waitFor("text:/^playing/", { timeout: 5000 });
});

test("a player played during a call waits for its end", async () => {
  const app = await start();
  await app.press("Play");
  await app.waitFor("text:/^playing/", { timeout: 5000 });
  await device(app, "call");
  await staysPaused(app);
  await app.press("Play");
  await staysPaused(app);
  await device(app, "hangup");
  await app.waitFor("text:/^playing/", { timeout: 5000 });
});

test("a player paused during a call stays paused after it", async () => {
  const app = await start();
  await app.press("Play");
  await app.waitFor("text:/^playing/", { timeout: 5000 });
  await device(app, "call");
  await app.press("Pause");
  await device(app, "hangup");
  await staysPaused(app);
});

test("a player whose headphones are unplugged during a call stays paused after it", async () => {
  const app = await start();
  await app.press("Play");
  await app.waitFor("text:/^playing/", { timeout: 5000 });
  await device(app, "call");
  await staysPaused(app);
  await device(app, "unplug");
  await device(app, "hangup");
  await staysPaused(app);
  await app.press("Play");
  await app.waitFor("text:/^playing/", { timeout: 5000 });
});

test("a playlist goes on in the background, where Android refuses the focus", async () => {
  const app = await start();
  await app.press("Play");
  await app.waitFor("text:/^playing/", { timeout: 5000 });
  await app.press("Finish");
  await device(app, "background");
  await app.waitFor("text:/^ended/", { timeout: 10000 });
  await app.wait(500);
  const { next } = read(app);
  await app.wait(1000);
  expect(read(app).next.state).toBe("playing");
  expect(read(app).next.at > next.at).toBe(true);
});
