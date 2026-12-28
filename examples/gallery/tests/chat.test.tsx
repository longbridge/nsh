// The AI Chat demo on a manual clock: the timer it builds and the changes
// asked of it, conversations that keep what is in them and go on writing out
// of sight, stopping, queueing, retrying, waiting for a connection, deleting
// and taking it back, and the phone's layout. The local CLIs are never asked
// unless chosen.
import { type App, expect, open, test } from "nsh/test";

const desktop = { platform: "macos", width: 1440, height: 1000, clock: {} } as const;
const phone = { platform: "ios", width: 390, height: 844, clock: {} } as const;

const start = async (options: typeof desktop | typeof phone, more = {}) => {
  const app = await open("../App.tsx", { ...options, ...more });
  await app.press("label:AI Chat");
  await app.waitFor("What should we build?");
  return app;
};

const ask = async (app: App, text: string) => {
  await app.type("id:composer", text);
  await app.press("label:Send");
};

/** Lets the reply being written, and what waits after it, end. */
const finish = async (app: App) => {
  await app.clock!.runFor(200);
  await app.waitFor("label:Reply status", { state: "gone", timeout: 60_000 });
};

/** What the timer shows, in seconds. The clock also goes on between the steps. */
const left = (app: App) => {
  const [m, s] = app.texts().find((t) => /^\d+:\d\d$/.test(t))!.split(":");
  return Number(m) * 60 + Number(s);
};

const build = async (app: App) => {
  await app.press("label:Build me a focus timer");
  await finish(app);
};

test("the first message builds a timer that runs beside the conversation", async () => {
  const app = await start(desktop);
  await app.press("label:Build me a focus timer");
  await app.waitFor("text:Writing FocusTimer.tsx");
  expect(app.shows("2 of 3")).toBe(true);
  // Its source is beside the conversation as it is written.
  await app.waitFor("label:FocusTimer.tsx");
  await finish(app);
  expect(app.shows("What should we build?")).toBe(false);
  expect(app.shows("label:Version 1: First version")).toBe(true);
  // The step, the footer and the source agree on how long it is.
  await app.press("label:Copy the source");
  const lines = (await app.clipboard())!.split("\n").length;
  expect(app.shows(`text:${lines} lines`)).toBe(true);
  expect(app.texts().some((t) => new RegExp(`^${lines} lines of code and \\d+ words in \\d+ s$`).test(t))).toBe(true);
  expect(app.shows("25:00")).toBe(true);
  await app.press("role:button[Start]");
  await app.clock!.runFor(10_000);
  await app.press("role:button[Pause]");
  expect(left(app)).toBeLessThan(25 * 60 - 9);
  expect(left(app)).toBeGreaterThan(24 * 60);
});

test("changes add up in the running timer, and an earlier version can be restored", async () => {
  const app = await start(desktop);
  await build(app);
  await app.press("role:button[Start]");
  await app.clock!.runFor(60_000);
  await app.press("role:button[Pause]");
  const kept = left(app);
  expect(kept).toBeLessThan(24 * 60 + 1);

  await app.press("label:Add a 5-minute break");
  await finish(app);
  expect(app.shows("role:button[Break]")).toBe(true);
  expect(left(app)).toBe(kept);
  // What is done is not offered again.
  expect(app.shows("label:Add a 5-minute break")).toBe(false);

  await app.press("label:Show today's sessions");
  await finish(app);
  expect(app.shows("0 done")).toBe(true);
  expect(app.shows("role:button[Break]")).toBe(true);
  expect(left(app)).toBe(kept);

  await app.press("label:Version 1: First version");
  expect(app.shows("role:button[Break]")).toBe(false);
  expect(left(app)).toBe(kept);
  await app.press("label:Restore version 1");
  expect(app.count("role:button[Break]")).toBe(0);
  expect(app.shows("v4")).toBe(true);
});

test("the source copied is the version on screen", async () => {
  const app = await start(desktop);
  await build(app);
  await app.press("label:Copy the source");
  const first = await app.clipboard();
  expect(first).toContain("export function FocusTimer");
  expect(first).not.toContain("BREAK");
  await app.press("label:Add a 5-minute break");
  await finish(app);
  await app.press("label:Copy the source");
  const second = (await app.clipboard())!;
  expect(second).toContain("const BREAK = 5;");
  const had = first!.split("\n");
  const added = second.split("\n").filter((line) => !had.includes(line)).length;
  const said = Number(app.texts().find((t) => /^\d+ lines changed$/.test(t))!.split(" ")[0]);
  // A line that was there before, like a closing brace, can be added again.
  expect(said).toBeGreaterThanOrEqual(added);
  expect(app.texts().some((t) => t.startsWith(`${said} lines of code and `))).toBe(true);
});

test("a conversation keeps its messages and its draft, and goes on writing out of sight", async () => {
  const app = await start(desktop);
  await app.press("label:Build me a focus timer");
  await app.waitFor("label:Reply status");
  await app.type("id:composer", "Half a thought");
  await app.press("label:Liked rows jump around");
  expect(app.value("id:composer")).toBe("");
  expect(app.shows("That fixed it, thanks.")).toBe(true);
  expect(app.shows("label:Writing a reply")).toBe(true);
  await app.waitFor("label:Unread", { timeout: 60_000 });
  expect(app.shows("label:Writing a reply")).toBe(false);
  await app.press("role:button[Focus timer]");
  expect(app.shows("label:Unread")).toBe(false);
  expect(app.value("id:composer")).toBe("Half a thought");
  expect(app.shows("That fixed it, thanks.")).toBe(false);
});

test("a conversation comes back where it was read", async () => {
  const app = await start(desktop);
  await app.press("label:Learning NSH from scratch");
  await app.clock!.runFor(300);
  await app.scroll("id:messages", -1500);
  await app.clock!.runFor(300);
  const row = "Can I animate a drawing?";
  const read = app.layout(row)!.y;
  await app.press("label:Liked rows jump around");
  await app.press("label:Learning NSH from scratch");
  await app.clock!.runFor(300);
  expect(app.shows("label:Jump to the latest message")).toBe(true);
  expect(Math.abs(app.layout(row)!.y - read)).toBeLessThan(2);
});

test("a reply stops where it is", async () => {
  const app = await start(desktop);
  await app.press("label:Why is an NSH list fast?");
  await app.waitFor("text:Writing");
  await app.press("label:Stop");
  expect(app.shows("You stopped this reply.")).toBe(true);
  expect(app.shows("label:Reply status")).toBe(false);
});

test("what is sent while a reply is written waits its turn, or is called off", async () => {
  const app = await start(desktop);
  await app.press("label:Build me a focus timer");
  await app.waitFor("label:Reply status");
  for (const text of ["Use a calmer color", "Never mind this"]) {
    await app.type("id:composer", text);
    await app.press("label:Send after this reply");
  }
  expect(app.count("text:Next")).toBe(2);
  await app.press("label:Do not send this >> nth=1");
  expect(app.shows("Never mind this")).toBe(false);
  await app.waitFor("label:Version 2: Calmer color", { timeout: 60_000 });
  expect(app.shows("Never mind this")).toBe(false);
});

test("a dropped reply says so, and goes on when retried", async () => {
  const app = await start(desktop);
  await app.type("id:composer", "/retry");
  await app.press("label:Send");
  await app.waitFor("role:button[Retry]", { timeout: 60_000 });
  expect(app.shows("The connection dropped before I finished.")).toBe(true);
  await app.press("role:button[Details]");
  await app.press("role:button[Hide details]");
  await app.press("role:button[Retry]");
  await finish(app);
  expect(app.shows("role:button[Retry]")).toBe(false);
});

test("a message written offline sends when the connection is back", async () => {
  const app = await start(desktop);
  await app.type("id:composer", "/offline");
  await app.press("label:Send");
  expect(app.shows("Sends when you are back online")).toBe(true);
  await app.waitFor("Sends when you are back online", { state: "gone" });
  await finish(app);
  expect(app.shows("label:Copy")).toBe(true);
});

test("the suggestions do not lose the network", async () => {
  const app = await start(desktop);
  await app.press("label:What can I animate without JS?");
  expect(app.shows("Sends when you are back online")).toBe(false);
  await finish(app);
  expect(app.shows("role:button[Animation without JS]")).toBe(true);
});

test("the arrows choose a command", async () => {
  const app = await start(desktop);
  await app.type("id:composer", "/");
  expect(app.shows("label:Commands")).toBe(true);
  await app.keyboard.press("down");
  await app.submit("id:composer");
  expect(app.shows("label:Commands")).toBe(false);
  await finish(app);
  expect(app.shows("role:button[Why lists are fast]")).toBe(true);
});

test("a deleted conversation can be taken back, and search looks into the messages", async () => {
  const app = await start(desktop);
  await app.press("label:Liked rows jump around");
  await app.press("label:More for Liked rows jump around");
  await app.press("text:Delete");
  expect(app.shows("role:button[Liked rows jump around]")).toBe(false);
  await app.press("role:button[Undo]");
  expect(app.shows("role:button[Liked rows jump around]")).toBe(true);
  await app.type("label:Search conversations", "looks liked");
  expect(app.shows("role:button[Liked rows jump around]")).toBe(true);
  expect(app.shows("role:button[Checking an app in CI]")).toBe(false);
});

test("a rating is one or the other", async () => {
  const app = await start(desktop);
  await build(app);
  await app.press("label:Good reply");
  await app.press("label:Bad reply");
  expect(app.accessibility("label:Good reply")?.selected ?? false).toBe(false);
});

test("the local CLIs answer only when chosen", async () => {
  const app = await start(desktop);
  await app.press("label:Answers from NSH");
  expect(app.shows("text:Scripted demo")).toBe(true);
  expect(app.shows("text:Claude (local CLI)")).toBe(true);
  await app.keyboard.press("escape");
  // A question no scenario answers is still answered here, in one line that says so.
  await ask(app, "What is the capital of France?");
  await finish(app);
  expect(app.shows("role:button[Retry]")).toBe(false);
  expect(app.shows("label:Answers from NSH")).toBe(true);
});

test("on a phone the timer runs in the reply and opens in a sheet", async () => {
  const app = await start(phone);
  expect(app.shows("label:New chat")).toBe(true);
  expect(app.shows("label:Search conversations")).toBe(false);
  await build(app);
  expect(app.shows("label:Close the app")).toBe(false);
  await app.press("role:button[Start]");
  await app.clock!.runFor(5000);
  await app.press("role:button[Pause]");
  expect(left(app)).toBeLessThan(25 * 60 - 4);
  await app.press("label:Open version 1");
  expect(app.shows("label:Version 1: First version")).toBe(true);
  await app.press("label:Close the app");
  await app.clock!.runFor(500);
  await app.press("label:Conversations");
  await app.press("label:Liked rows jump around");
  await app.clock!.runFor(500);
  expect(app.shows("That fixed it, thanks.")).toBe(true);
  expect(app.shows("label:Search conversations")).toBe(false);
});

test("with reduced motion everything lands at once", async () => {
  const app = await start(desktop, { reducedMotion: true });
  await app.press("label:Build me a focus timer");
  expect(app.shows("What should we build?")).toBe(false);
  await finish(app);
  await app.press("label:Close the app");
  expect(app.shows("label:Close the app")).toBe(false);
});

test("the mascot of the empty state becomes the mark of the first reply", async () => {
  const app = await start(desktop);
  expect(app.shows("id:mascot")).toBe(true);
  await app.press("label:Build me a focus timer");
  await app.waitFor("id:mascot", { state: "gone" });
  expect(app.viewStyle("id:mark")?.opacity).toBe(1);
  await finish(app);
  expect(app.count("id:mark")).toBe(1);
  // A second question leaves one mark, beside the newest reply.
  await ask(app, "Add a 5-minute break");
  await finish(app);
  expect(app.count("id:mark")).toBe(1);
  await app.press("label:New chat");
  await app.waitFor("id:mascot");
});

test("the mascot goes when there is no reply to go to", async () => {
  const app = await start(desktop);
  await app.press("label:Keep a chat at the end");
  await app.waitFor("id:mascot", { state: "gone" });
  await app.press("label:New chat");
  await app.waitFor("id:mascot");
  await ask(app, "/offline");
  await app.waitFor("id:mascot", { state: "gone" });
  await app.waitFor("id:mark", { timeout: 20_000 });
  expect(app.viewStyle("id:mark")?.opacity).toBe(1);
});

test("pressing the mascot sends nothing and keeps the draft", async () => {
  const app = await start(desktop);
  await app.type("id:composer", "Hello");
  for (let i = 0; i < 5; i++) await app.press("id:mascot");
  await app.clock!.runFor(4000);
  expect(app.shows("What should we build?")).toBe(true);
  await app.press("label:Send");
  await finish(app);
  expect(app.shows("Hello")).toBe(true);
});

/** Presses the mascot `times` times, `gap` ms from one to the next, and lets it come to rest. */
const poke = async (times: number, gap: number) => {
  const app = await open("./fixtures/mascot.tsx", { platform: "macos", width: 300, height: 300, clock: {} });
  app.clock!.pause();
  for (let i = 0; i < times; i++) {
    await app.press("id:mascot");
    await app.clock!.runFor(gap);
  }
  await app.clock!.runFor(3000);
  return app;
};

test("four quick presses make the mascot dizzy, slower or fewer ones do not", async () => {
  expect((await poke(4, 200)).shows("text:Circles 4")).toBe(true);
  expect((await poke(4, 600)).shows("text:Circles 4")).toBe(true);
  expect((await poke(4, 800)).shows("text:Circles 0")).toBe(true);
  expect((await poke(3, 200)).shows("text:Circles 0")).toBe(true);
});

test("the mascot has no timer waiting in the background, and goes on when the app is back", async () => {
  const app = await open("./fixtures/mascot.tsx", { platform: "macos", width: 300, height: 300, clock: {} });
  // The next blink and the next small move, at least.
  expect(app.shows("text:Timers 0")).toBe(false);
  await app.setLifecycle("background");
  await app.clock!.runFor(20_000);
  expect(app.shows("text:Timers 0")).toBe(true);
  await app.setLifecycle("active");
  await app.clock!.runFor(20_000);
  expect(app.shows("text:Timers 0")).toBe(false);
});
