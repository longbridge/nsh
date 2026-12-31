// The AI Chat demo on a manual clock: the timer it builds and the changes
// asked of it, conversations that keep what is in them and go on writing out
// of sight, stopping, queueing, retrying, waiting for a connection, deleting
// and taking it back, and the phone's layout. The local CLIs are never asked
// unless chosen.
import { type App, expect, open, test } from "nsh/test";
import { explain, notStarted } from "../demos/chat/local";

const desktop = { platform: "macos", width: 1440, height: 1000, clock: {} } as const;
const phone = { platform: "ios", width: 390, height: 844, clock: {} } as const;

type Device = { platform: "macos" | "ios"; width: number; height: number; clock: {} };
const start = async (options: Device, more = {}) => {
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
  await ask(app, "When does a computed value run again?");
  expect(app.shows("Sends when you are back online")).toBe(false);
  await finish(app);
  expect(app.shows("role:button[Computed values]")).toBe(true);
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

// --- The live cards ---------------------------------------------------------

/** Whether a text on screen has `part` in it. */
const says = (app: App, part: string) => app.texts().some((t) => t.includes(part));

/** Drags the slider `label` to its start, then on until `text` shows. */
const slide = async (app: App, label: string, text: string) => {
  await app.drag(`label:${label}`, { x: -900, y: 0 });
  for (let i = 0; i < 60 && !app.shows(text); i++) await app.drag(`label:${label}`, { x: 16, y: 0 });
};

/** Plays the command `name` and lets its reply end. */
const play = async (app: App, name: string) => {
  await ask(app, `/${name}`);
  await finish(app);
};

test("every command answers, and names its conversation", async () => {
  const app = await start(desktop);
  await app.type("id:composer", "/");
  const commands = app.texts().filter((t) => /^\/[a-z]+$/.test(t));
  expect(commands.length).toBe(10);
  await app.clear("id:composer");
  for (const command of commands.filter((c) => c !== "/retry")) {
    await app.press("label:New chat");
    await ask(app, command);
    // One of them waits for the network first.
    await app.waitFor("label:Good reply", { timeout: 60_000 });
    expect(app.shows("role:button[Retry]")).toBe(false);
    expect(app.shows("label:Good reply")).toBe(true);
    expect(app.shows(`role:button[${command}]`)).toBe(false);
  }
});

test("the plot changes its week, and is as it was left when the conversation opens again", async () => {
  const app = await start(desktop);
  await play(app, "plot");
  expect(app.shows("text:7 h 5 min")).toBe(true);
  await app.press("text:Last week");
  await app.press("text:Line");
  expect(app.shows("text:5 h 25 min")).toBe(true);
  await app.press("label:Liked rows jump around");
  await app.press("role:button[A week of focus]");
  expect(app.shows("text:5 h 25 min")).toBe(true);
  expect(app.accessibility("role:tab[Last week]")?.selected).toBe(true);
});

test("the list keeps few of its rows, and a mark stays with its row", async () => {
  const app = await start(desktop);
  await play(app, "list");
  const exist = () => Number(app.texts().at(app.texts().indexOf("exist right now") - 1));
  expect(exist()).toBeGreaterThan(5);
  expect(exist()).toBeLessThan(60);
  await app.press("label:Row 2");
  await app.press("label:Go to the last row");
  expect(app.shows("label:Row 10,000")).toBe(true);
  expect(app.shows("label:Row 2")).toBe(false);
  expect(exist()).toBeLessThan(60);
  await app.press("label:Go to the first row");
  expect(app.accessibility("label:Row 2")?.checked).toBe("true");
  expect(app.accessibility("label:Row 3")?.checked).toBe("false");
  expect(app.shows("text:1 marked")).toBe(true);
});

test("the weather gives its advice for the hour picked", async () => {
  const app = await start(desktop);
  await play(app, "weather");
  expect(app.shows("text:Take a jacket")).toBe(true);
  expect(app.shows("text:16°")).toBe(true);
  await app.press("text:°F");
  expect(app.shows("text:61°")).toBe(true);
  await slide(app, "Going out at", "13:00, 5% chance of rain");
  expect(app.shows("13:00, 5% chance of rain")).toBe(true);
  expect(app.shows("text:No jacket needed")).toBe(true);
});

test("the riddle's price can be tried until it fits", async () => {
  const app = await start(desktop);
  await play(app, "think");
  expect(app.texts().some((t) => /^Thought for \d+ s$/.test(t))).toBe(true);
  expect(app.shows("10¢ too much")).toBe(true);
  await slide(app, "The ball's price", "2¢ too little");
  expect(app.shows("2¢ too little")).toBe(true);
  await slide(app, "The ball's price", "That is it");
  expect(app.shows("That is it")).toBe(true);
  expect(app.shows("text:$1.10")).toBe(true);
});

test("a search shows its pages one by one, and each opens", async () => {
  const app = await start(desktop);
  await ask(app, "/docs");
  await app.waitFor("label:Source 1: Lists");
  expect(app.shows("label:Source 4: Animation")).toBe(false);
  await finish(app);
  await app.press("label:Source 4: Animation");
  expect(says(app, "Anything that can be an animated value should be one.")).toBe(true);
  await app.press("role:button[Open the page]");
  expect(app.openedUrls()).toEqual(["https://nsh.dev/docs/animation/#what-runs-where"]);
  // The numbers in the text are the sources, not text in brackets.
  expect(says(app, "[1]")).toBe(false);
  expect(app.count("role:link")).toBe(4);
});

/** Has the reply written again; the clock stands still so its start can be seen. */
const again = async (app: App) => {
  app.clock!.pause();
  await app.press("label:Regenerate");
  expect(app.shows("label:Reply status")).toBe(true);
};

test("a reply written again keeps its card, the card's state and its sources", async () => {
  const app = await start(desktop);
  await play(app, "plot");
  await app.press("text:Last week");
  await app.press("label:Good reply");
  await again(app);
  expect(app.shows("text:5 h 25 min")).toBe(true);
  await app.clock!.runFor(20_000);
  app.clock!.resume();
  expect(app.shows("label:Reply status")).toBe(false);
  expect(app.count("text:Focus time")).toBe(1);
  expect(app.shows("text:5 h 25 min")).toBe(true);
  expect(app.accessibility("role:tab[Last week]")?.selected).toBe(true);
  expect(says(app, "The numbers are made up")).toBe(true);

  await app.press("label:New chat");
  await play(app, "docs");
  await app.press("label:Source 4: Animation");
  await again(app);
  await app.clock!.runFor(20_000);
  expect(app.shows("label:Reply status")).toBe(false);
  expect(app.count("text:NSH documentation")).toBe(1);
  expect(app.count("role:link")).toBe(4);
  expect(app.shows("role:button[Open the page]")).toBe(true);
  expect(app.shows("text:Read the pages")).toBe(true);
});

test("the suggestions stay in the composer's width, two and two where they do not fit, and make way for the commands", async () => {
  const labels = ["Build me a focus timer", "What is in this photo?", "Plot my focus time", "Why is an NSH list fast?"];
  for (const width of [1440, 1100, 800]) {
    const app = await start({ ...desktop, width });
    const at = labels.map((l) => app.layout(`label:${l}`)!);
    // Where a line holds them all depends on the font; none is ever alone on one.
    for (const { y } of at) expect(at.filter((b) => b.y === y).length % 2).toBe(0);
    expect(Math.max(...at.map((b) => b.x + b.width)) - Math.min(...at.map((b) => b.x))).toBeLessThan(681);
    await app.type("id:composer", "/");
    await app.clock!.runFor(200);
    expect(app.shows("role:button[Plot my focus time]")).toBe(false);
    await app.clear("id:composer");
    await app.clock!.runFor(200);
    expect(app.shows("role:button[Plot my focus time]")).toBe(true);
  }
});

test("what the photo shows is told part by part", async () => {
  const app = await start(desktop);
  await app.press("label:What is in this photo?");
  await finish(app);
  expect(app.shows("launch-at-night.jpg")).toBe(true);
  await app.press("role:button[Legs]");
  expect(says(app, "Folded out, they hold the booster up.")).toBe(true);
  await app.press("role:button[Floodlight]");
  expect(says(app, "Folded out, they hold the booster up.")).toBe(false);
  await app.press("role:button[Floodlight]");
  expect(app.accessibility("role:button[Floodlight]")?.selected).toBe(false);
});

test("a file of the user's is not described", async () => {
  const app = await start(desktop);
  app.onPick(() => [{ name: "mine.png", type: "image/png", data: new Uint8Array([1, 2, 3]) }]);
  await app.press("label:Add");
  await app.press("label:Choose a photo");
  await app.waitFor("mine.png");
  await ask(app, "What is in this photo?");
  await finish(app);
  expect(says(app, "I cannot open what you attached")).toBe(true);
  expect(app.shows("role:button[Legs]")).toBe(false);
});

test("the dots play, wait while the code is busy, and stop", async () => {
  const app = await start(desktop);
  await play(app, "motion");
  expect(app.accessibility("role:button[Keep JS busy for 1 s]")?.disabled).toBe(true);
  await app.press("label:Play the dots");
  await app.clock!.runFor(400);
  await app.press("role:button[Keep JS busy for 1 s]");
  await app.clock!.runFor(400);
  expect(app.shows("role:button[Keep JS busy for 1 s]")).toBe(true);
  await app.press("label:Stop the dots");
  expect(app.shows("label:Play the dots")).toBe(true);
});

test("the arrows reach a command that is out of sight", async () => {
  const app = await start({ ...desktop, height: 620 });
  await app.type("id:composer", "/");
  await app.keyboard.press("up");
  await app.clock!.runFor(300);
  expect(app.accessibility("role:option[When does a computed value run again?]")?.selected).toBe(true);
  expect(app.layout("role:option[When does a computed value run again?]")?.clipped).toBe(false);
});

test("the sidebar's conversations hold live cards too", async () => {
  const app = await start(desktop);
  await app.press("role:button[An evening in Lisbon]");
  expect(app.shows("Lisbon, an autumn day")).toBe(true);
  await app.press("text:°F");
  await app.press("role:button[Reading a photo]");
  await app.press("role:button[Booster]");
  await app.press("role:button[An evening in Lisbon]");
  expect(app.shows("text:61°")).toBe(true);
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

// --- What goes on, and what ends --------------------------------------------

/** The demo alone, with its timers, animations and (played) CLIs counted. */
const counted = async (options: typeof desktop | typeof phone = desktop) => {
  const app = await open("./fixtures/chat.tsx", options);
  await app.waitFor("What should we build?");
  return app;
};
const count = async (app: App, what: "Timers" | "moves" | "loops" | "CLIs") => {
  await app.clock!.runFor(40);
  return Number(new RegExp(`${what} (\\d+)`).exec(app.texts().find((t) => t.startsWith("Timers "))!)![1]);
};
/** What the CLI was asked the `n`th time. */
const asked = (app: App, n: number) => app.texts().filter((t) => t.startsWith("User: "))[n - 1];
/** Steps the clock, which stands still from here, to where `selector` shows: a reply is caught in the middle. */
const until = async (app: App, selector: string) => {
  app.clock!.pause();
  for (let i = 0; i < 400 && !app.shows(selector); i++) await app.clock!.runFor(20);
  expect(app.shows(selector)).toBe(true);
};
const useClaude = async (app: App) => {
  await app.press("label:Answers from NSH");
  await app.press("text:Claude (local CLI)");
};
const remove = async (app: App, title: string) => {
  await app.press(`label:More for ${title}`);
  await app.press("text:Delete");
};
const attach = async (app: App) => {
  app.onPick(() => [{ name: "mine.png", type: "image/png", data: new Uint8Array([1, 2, 3]) }]);
  await app.press("label:Add");
  await app.press("label:Choose a photo");
  await app.waitFor("mine.png");
};

test("the app beside a conversation is that conversation's", async () => {
  const app = await start(desktop);
  await build(app);
  await app.press("label:Add a 5-minute break");
  await finish(app);
  await app.press("label:New chat");
  await play(app, "timer");
  await app.press("role:button[Start]");
  await app.clock!.runFor(9000);
  await app.press("role:button[Pause]");
  expect(app.shows("role:button[Break]")).toBe(false);
  await app.press("role:button[Focus timer] >> nth=1");
  await app.clock!.runFor(1000);
  expect(app.shows("label:Version 2: 5-minute break")).toBe(true);
  expect(app.shows("role:button[Break]")).toBe(true);
  expect(left(app)).toBe(25 * 60);
  // What is done in it is done to its own timer.
  await app.press("role:button[5 min] >> nth=0");
  await app.press("role:button[Focus timer] >> nth=0");
  await app.clock!.runFor(1000);
  expect(left(app)).toBeLessThan(25 * 60);
  expect(left(app)).toBeGreaterThan(20 * 60);
});

test("on a phone the app in the sheet is that conversation's, and the timer stays in its reply when a version is restored", async () => {
  const app = await start(phone);
  await build(app);
  await app.press("label:New chat");
  await app.clock!.runFor(800);
  await build(app);
  await app.press("label:Use a calmer color");
  await finish(app);
  await app.press("label:Open version 2");
  await app.press("label:Version 1: First version");
  await app.press("label:Restore version 1");
  await app.press("label:Close the app");
  await app.clock!.runFor(800);
  // No reply built the version restored: the app runs in the last one that built any, and says what it is.
  expect(app.count("role:button[Start]")).toBe(1);
  expect(app.shows("Version 3 · First version, restored")).toBe(true);
  await app.press("label:Open version 3");
  expect(app.shows("label:Version 3: First version, restored")).toBe(true);
  await app.press("label:Close the app");
  await app.clock!.runFor(800);
  await app.press("label:Conversations");
  await app.press("role:button[Focus timer] >> nth=1");
  await app.clock!.runFor(800);
  await app.press("label:Open version 1");
  expect(app.count("text:v1")).toBe(1);
  expect(app.shows("text:v2")).toBe(false);
});

/** Stops the reply; what it had under way ends. */
const halt = async (app: App) => {
  await app.press("label:Stop");
  await app.clock!.runFor(1500);
};

test("a stop is at once", async () => {
  const app = await start(desktop);
  await app.press("label:Build me a focus timer");
  await until(app, "text:Planning the timer");
  await app.press("label:Stop");
  expect(app.shows("You stopped this reply.")).toBe(true);
  expect(app.shows("label:Reply status")).toBe(false);
});

test("a reply that was stopped makes what is missing when it is written again", async () => {
  const app = await start(desktop);
  await app.press("label:Build me a focus timer");
  await until(app, "text:Writing FocusTimer.tsx");
  await halt(app);
  await app.press("label:Regenerate");
  app.clock!.resume();
  await finish(app);
  expect(says(app, "Here is your focus timer")).toBe(true);
  expect(app.shows("label:Version 1: First version")).toBe(true);
  expect(left(app)).toBe(25 * 60);

  // A change stopped on its way is made too; one that is there is not made twice.
  app.clock!.pause();
  await app.press("label:Add a 5-minute break");
  await until(app, "text:Planning the change");
  await halt(app);
  await app.press("label:Regenerate >> nth=1");
  app.clock!.resume();
  await finish(app);
  expect(app.shows("role:button[Break]")).toBe(true);
  await app.press("label:Regenerate >> nth=1");
  await finish(app);
  expect(app.shows("label:Version 2: 5-minute break")).toBe(true);
  expect(app.shows("text:v3")).toBe(false);
});

test("a search that was stopped says so, and is done whole when written again", async () => {
  const app = await start(desktop);
  app.clock!.pause();
  await ask(app, "/docs");
  await until(app, "text:Searching the documentation");
  await halt(app);
  await app.press("label:Regenerate");
  await until(app, "label:Source 1: Lists");
  await halt(app);
  expect(app.shows("text:Searching")).toBe(false);
  expect(app.texts().some((t) => /^Stopped after \d of 4 pages$/.test(t))).toBe(true);
  await app.press("label:Regenerate");
  app.clock!.resume();
  await finish(app);
  expect(app.count("text:NSH documentation")).toBe(1);
  expect(app.shows("label:Source 4: Animation")).toBe(true);
  expect(app.count("role:link")).toBe(4);
  expect(says(app, "[1]")).toBe(false);
});

test("an earlier version restored while the next is planned keeps its number", async () => {
  const app = await start(desktop);
  await build(app);
  await app.press("label:Add a 5-minute break");
  await finish(app);
  await app.press("label:Version 1: First version");
  app.clock!.pause();
  await app.press("label:Show today's sessions");
  await until(app, "text:Planning the change");
  await app.press("label:Restore version 1");
  app.clock!.resume();
  await finish(app);
  expect(app.texts().filter((t) => /^v\d$/.test(t))).toEqual(["v4", "v3", "v2", "v1"]);
});

test("the mark beside a reply moves on its own while words come in", async () => {
  const app = await counted();
  app.clock!.pause();
  await ask(app, "Which one is it?");
  // Its loop has begun some time after the first words.
  for (let i = 0; i < 40 && !says(app, "I am a scr"); i++) await app.clock!.runFor(50);
  await app.clock!.runFor(400);
  const before = { moves: await count(app, "moves"), loops: await count(app, "loops") };
  const words = app.texts().find((t) => t.startsWith("I am a scr"))!.length;
  await app.clock!.runFor(500);
  expect(says(app, "I am a scr")).toBe(true);
  expect(app.shows("label:Reply status")).toBe(true);
  expect(app.texts().join("").length).toBeGreaterThan(words);
  // The loop to write by began, and the words start nothing.
  expect(before.loops).toBeGreaterThan(0);
  expect((await count(app, "moves")) - before.moves).toBeLessThan(6);
  expect(await count(app, "loops")).toBe(before.loops);
});

test("a deleted conversation does nothing more, and goes on when it is taken back", async () => {
  const app = await counted();
  await useClaude(app);
  app.clock!.pause();
  await ask(app, "First question");
  await app.type("id:composer", "Second question");
  await app.press("label:Send after this reply");
  expect(await count(app, "CLIs")).toBe(1);
  await remove(app, "First question");
  expect(await count(app, "CLIs")).toBe(0);
  await app.clock!.runFor(3000);
  expect(app.shows("id:asked-2")).toBe(false);
  await app.press("role:button[Undo]");
  expect(app.shows("You stopped this reply.")).toBe(true);
  app.clock!.resume();
  await app.waitFor("Answer 2.", { timeout: 20_000 });
  expect(asked(app, 2)).toContain("Second question");
});

test("a message that waits for the network does not leave a deleted conversation", async () => {
  const app = await start(desktop);
  app.clock!.pause();
  await ask(app, "/offline");
  await remove(app, "When does a computed value run again?");
  await app.clock!.runFor(5000);
  await app.press("role:button[Undo]");
  expect(app.shows("Sends when you are back online")).toBe(true);
  app.clock!.resume();
  await app.waitFor("label:Good reply", { timeout: 60_000 });
  expect(app.shows("Sends when you are back online")).toBe(false);
});

test("nothing goes on once the demo is left", async () => {
  const app = await counted();
  // A timer that runs in a conversation deleted for good, one in a conversation that can still be taken back.
  for (let i = 0; i < 2; i++) {
    if (i) await app.press("label:New chat");
    await play(app, "timer");
    await app.press("role:button[Start]");
    await app.clock!.runFor(300);
    await remove(app, "Focus timer");
    if (!i) await app.waitFor("role:button[Undo]", { state: "gone", timeout: 60_000 });
  }
  // And a message that waits, a CLI that answers.
  app.clock!.pause();
  await ask(app, "/offline");
  await app.press("label:New chat");
  await useClaude(app);
  await ask(app, "First question");
  await app.type("id:composer", "Second question");
  await app.press("label:Send after this reply");
  expect(await count(app, "CLIs")).toBe(1);
  await app.press("label:Leave the demo");
  expect(await count(app, "CLIs")).toBe(0);
  expect(await count(app, "Timers")).toBe(0);
  await app.clock!.runFor(20_000);
  expect(await count(app, "Timers")).toBe(0);
  expect(app.shows("id:asked-2")).toBe(false);
});

test("no second reply begins while a message waits for the network", async () => {
  const app = await counted();
  await ask(app, "Hello");
  await finish(app);
  await ask(app, "/retry");
  await app.waitFor("role:button[Retry]", { timeout: 60_000 });
  app.clock!.pause();
  await ask(app, "/offline");
  await useClaude(app);
  expect(await count(app, "CLIs")).toBe(0);
  for (const button of ["label:Regenerate", "role:button[Retry]"]) {
    await app.press(button).catch(() => {});
    expect(await count(app, "CLIs")).toBe(0);
    expect(app.enabled(button)).toBe(false);
  }
  // Back online, the message that waited is answered, alone.
  await until(app, "label:Stop");
  expect(await count(app, "CLIs")).toBeLessThan(2);
  await app.press("label:Stop");
  expect(await count(app, "CLIs")).toBe(0);
  expect(app.enabled("role:button[Retry]")).toBe(true);
  await app.press("label:Leave the demo");
  expect(await count(app, "CLIs")).toBe(0);
  expect(await count(app, "Timers")).toBe(0);
});

test("a conversation deleted in the drawer is had back in the sidebar that takes its place", async () => {
  const app = await start(desktop, { width: 1100 });
  await build(app);
  await app.clock!.runFor(600);
  const drawer = async () => {
    await app.press("label:Conversations");
    await app.clock!.runFor(600);
  };
  await drawer();
  await remove(app, "Focus timer");
  await app.clock!.runFor(1000);
  // Its app is gone with it, so the sidebar has room again.
  expect(app.shows("label:Conversations")).toBe(false);
  expect(app.shows("Deleted “Focus timer”")).toBe(true);
  await app.press("role:button[Undo]");
  await app.clock!.runFor(1000);
  expect(app.shows("label:Version 1: First version")).toBe(true);
  // The drawer does not open again by itself.
  expect(app.shows("label:Search conversations")).toBe(false);
  await drawer();
  await remove(app, "Focus timer");
  await app.waitFor("role:button[Undo]", { state: "gone", timeout: 60_000 });
  expect(app.shows("label:Focus timer")).toBe(false);
});

test("what is typed and attached in a new chat is there again", async () => {
  const app = await start(desktop);
  await app.press("label:Liked rows jump around");
  await remove(app, "Liked rows jump around");
  await app.type("id:composer", "Not sent yet");
  await attach(app);
  await app.press("role:button[Undo]");
  expect(app.value("id:composer")).toBe("");
  expect(app.shows("mine.png")).toBe(false);
  await app.press("label:New chat");
  expect(app.value("id:composer")).toBe("Not sent yet");
  expect(app.shows("mine.png")).toBe(true);
  // Sent, it is a conversation like the others, and the next new one is empty.
  await app.press("label:Send");
  await finish(app);
  await app.press("label:New chat");
  expect(app.value("id:composer")).toBe("");
  expect(app.shows("mine.png")).toBe(false);
});

test("a CLI answers the question it is asked again, from the start", async () => {
  const app = await counted();
  await useClaude(app);
  await ask(app, "First question");
  await finish(app);
  await ask(app, "Second question");
  await finish(app);
  expect(asked(app, 2)).toBe("User: First question\n\nAssistant: Answer 1.\n\nUser: Second question");
  await app.press("label:Regenerate >> nth=0");
  await finish(app);
  expect(asked(app, 3)).toBe("User: First question");
});

test("another model does not go on in the middle of a reply", async () => {
  const app = await counted();
  await ask(app, "/retry");
  await app.waitFor("role:button[Retry]", { timeout: 60_000 });
  await useClaude(app);
  await app.press("role:button[Retry]");
  await finish(app);
  expect(app.shows("text:Answer 1.")).toBe(true);
  expect(says(app, "builds the app, opens it")).toBe(false);
});

test("an attachment waits with its message, and is not taken for the demo's photo", async () => {
  const app = await start(desktop);
  await app.press("label:Build me a focus timer");
  await app.waitFor("label:Reply status");
  await attach(app);
  await app.type("id:composer", "What is in this photo?");
  await app.press("label:Send after this reply");
  expect(app.shows("mine.png")).toBe(true);
  expect(app.shows("label:Remove the attachment")).toBe(false);
  await app.waitFor("label:Good reply >> nth=1", { timeout: 60_000 });
  expect(app.shows("mine.png")).toBe(true);
  expect(says(app, "I cannot open what you attached")).toBe(true);
  expect(app.shows("launch-at-night.jpg")).toBe(false);

  await app.press("label:New chat");
  await ask(app, "/offline");
  await attach(app);
  await app.type("id:composer", "And this?");
  await app.press("label:Send");
  await app.waitFor("label:Good reply >> nth=1", { timeout: 60_000 });
  expect(app.shows("mine.png")).toBe(true);
  expect(says(app, "I cannot open what you attached")).toBe(true);
});

test("a CLI is told of an attachment it cannot open, and so is the user", async () => {
  const app = await counted();
  await attach(app);
  expect(app.shows("Claude cannot open attachments here. It gets the name only.")).toBe(false);
  await useClaude(app);
  expect(app.shows("Claude cannot open attachments here. It gets the name only.")).toBe(true);
  await ask(app, "What is this?");
  expect(asked(app, 1)).toContain('User: What is this?\n[The user attached "mine.png". You only have its name and cannot open it');
});

test("a version without a break starts a session, not the rest of one", async () => {
  const app = await start(desktop);
  await build(app);
  await app.press("label:Add a 5-minute break");
  await finish(app);
  await app.press("role:button[Break]");
  await app.press("role:button[Start]");
  await app.clock!.runFor(3000);
  await app.press("label:Version 1: First version");
  expect(left(app)).toBe(25 * 60);
  expect(app.shows("role:button[Start]")).toBe(true);
  expect(app.accessibility("role:button[25 min]")?.selected).toBe(true);
  await app.press("role:button[Reset]");
  expect(left(app)).toBe(25 * 60);
  // The version with the break starts where this one is, and has its break as before.
  await app.press("label:Version 2: 5-minute break");
  expect(app.accessibility("role:button[Focus]")?.selected).toBe(true);
  expect(left(app)).toBe(25 * 60);
  await app.press("role:button[Break]");
  expect(left(app)).toBe(5 * 60);
});

test("the photo's spots are for the pointer, its names for everyone", async () => {
  const app = await start(desktop);
  await play(app, "photo");
  for (let i = 0; i < 5; i++) expect(app.shows(`role:button[${["Light trail", "Clouds", "Booster", "Legs", "Floodlight"][i]}]`)).toBe(true);
  await app.press("id:spot-4");
  expect(app.accessibility("role:button[Floodlight]")?.selected).toBe(true);

  // The Tab key goes from the number in the text past the photo to the first name.
  const parts = await open("./fixtures/chat-parts.tsx", desktop);
  await parts.keyboard.press("tab");
  await parts.keyboard.press("enter");
  expect(parts.openedUrls().length).toBe(1);
  await parts.keyboard.press("tab");
  await parts.keyboard.press("space");
  expect(parts.accessibility("role:button[Light trail]")?.selected).toBe(true);
});

test("a number in the text opens its source; a finger's tap shows it first", async () => {
  const page = "https://nsh.dev/docs/";
  const app = await start(desktop);
  await play(app, "docs");
  await app.press("role:link >> nth=0");
  expect(app.openedUrls().length).toBe(1);
  expect(app.openedUrls()[0]).toContain(page);

  const small = await start(phone);
  await play(small, "docs");
  await small.press("role:link >> nth=0");
  await small.clock!.runFor(400);
  expect(small.openedUrls()).toEqual([]);
  await small.press("role:button[Open the page]");
  expect(small.openedUrls().length).toBe(1);
});

test("a new chat during the flight has its mascot in place", async () => {
  const app = await counted();
  app.clock!.pause();
  /** How much it moves when pressed: on its way, or as the small mark, it does not hop. */
  const hop = async () => {
    const before = await count(app, "moves");
    await app.press("id:mascot");
    return (await count(app, "moves")) - before;
  };
  expect(await hop()).toBeGreaterThan(1);
  await app.clock!.runFor(3000);
  await app.press("label:Build me a focus timer");
  await app.clock!.runFor(150);
  await app.press("label:New chat");
  await app.clock!.runFor(3000);
  expect(await hop()).toBeGreaterThan(1);
  // It is itself again: it can go to the next reply.
  await app.press("label:Build me a focus timer");
  await app.clock!.runFor(1000);
  expect(app.shows("id:mascot")).toBe(false);
  expect(app.viewStyle("id:mark")?.opacity).toBe(1);
});

test("a screen reader hears where a reply is", async () => {
  const app = await start(desktop);
  const heard = () => app.accessibility("id:reply-phase")?.label ?? "";
  expect(heard()).toBe("");
  app.clock!.pause();
  await ask(app, "/retry");
  await until(app, "text:Writing");
  expect(heard()).toBe("Writing");
  app.clock!.resume();
  await app.waitFor("role:button[Retry]", { timeout: 60_000 });
  expect(heard()).toBe("The connection dropped before I finished.");
  await app.press("role:button[Retry]");
  await finish(app);
  expect(heard()).toBe("Reply finished");
});

test("only a CLI that did not start is called missing", () => {
  expect(notStarted("Claude", Object.assign(new Error("no"), { code: "ENOENT" })).text).toContain("not installed");
  expect(explain("Claude", "model: sonnet-0 not found")).toBe("The claude CLI stopped before it answered.");
  expect(explain("Claude", "The author field is missing")).toBe("The claude CLI stopped before it answered.");
  expect(explain("Codex", "Not logged in. Please run /login")).toContain("not signed in");
  expect(explain("Codex", "error: unexpected argument '--json'")).toContain("too old");
});
