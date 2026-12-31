import { expect, open, test } from "nsh/test";

/** Resolves after `ms` of real time. */
const later = (ms: number) => new Promise<void>((resolve) => setTimeout(resolve, ms));

test("the launch parameters and the host's events reach the app", async () => {
  const app = await open("./App.tsx", { host: { params: { user: "Ada" } } });
  expect(app.shows("Hello, Ada")).toBe(true);
  await app.host.send("message", { text: "hi" });
  expect(app.shows("message hi")).toBe(true);
});

test("without parameters the app reads none", async () => {
  const app = await open("./App.tsx");
  expect(app.shows("Hello, guest")).toBe(true);
});

test("the test's handlers answer the app's calls and hear its posts", async () => {
  const app = await open("./App.tsx", {
    host: {
      handlers: {
        profile: async (data: unknown) => ({ name: `Ada ${(data as { id: number }).id}` }),
        fixed: { name: "Grace" },
        failing: () => {
          throw new Error("offline");
        },
        analytics: null,
      },
    },
  });
  await app.press("Ask");
  expect(app.shows("answer Ada 7")).toBe(true);
  await app.press("Ask the fixed");
  expect(app.shows("answer Grace")).toBe(true);
  await app.press("Ask the failing");
  expect(app.shows("failed offline")).toBe(true);
  await app.press("Ask nobody");
  expect(app.texts()).toContain('failed host.call("nobody"): the embedding app handles no "nobody"');
  await app.press("Post");
  expect(app.host.calls()).toEqual([
    { name: "profile", data: { id: 7 } },
    { name: "fixed", data: { id: 7 } },
    { name: "failing", data: { id: 7 } },
  ]);
  expect(app.host.posts()).toEqual([{ name: "analytics", data: { screen: "home" } }]);
});

test("a press ends once the answers to the calls it made show", async () => {
  // Each answer comes from the test's thread, at its own pace: however it
  // falls against the engine's turns, the press waits for it.
  let asked = 0;
  const app = await open("./App.tsx", {
    host: { handlers: { profile: async () => ({ name: `Ada ${++asked}` }) } },
  });
  for (let i = 1; i <= 40; i++) {
    await app.press("Ask");
    expect(app.shows(`answer Ada ${i}`)).toBe(true);
  }
});

for (const clock of [undefined, {}]) {
  test(`an event sent while waitFor waits reaches the app on ${clock ? "a manual" : "the system's"} clock`, async () => {
    const app = await open("./App.tsx", { clock });
    const sent = later(50).then(() => app.host.send("message", { text: "later" }));
    await app.waitFor("message later", { timeout: 2000 });
    await sent;
  });
}

test("a step taken while waitFor waits brings what it waits for", async () => {
  const app = await open("./App.tsx", { host: { handlers: { fixed: { name: "Grace" } } } });
  await Promise.all([app.waitFor("answer Grace", { timeout: 2000 }), app.press("Ask the fixed")]);
  await Promise.all([
    app.waitFor("no message", { state: "gone", timeout: 2000 }),
    app.host.send("message", { text: "hi" }),
  ]);
});

test("a read while waitFor waits takes its turn", async () => {
  const app = await open("./App.tsx");
  const waited = app.waitFor("message hi", { timeout: 2000 });
  // The wait is under way by then.
  await later(50);
  const started = Date.now();
  expect(app.shows("no message")).toBe(true);
  expect(Date.now() - started).toBeLessThan(1000);
  await app.host.send("message", { text: "hi" });
  await waited;
});

test("waitFor gives up after its timeout, whatever steps run meanwhile", async () => {
  const app = await open("./App.tsx");
  const started = Date.now();
  const failed = app.waitFor("Nobody", { timeout: 1000 }).then(
    () => null,
    (e: Error & { code?: string }) => e,
  );
  await app.host.send("message", { text: "hi" });
  const error = await failed;
  const took = Date.now() - started;
  expect(error!.message).toContain('`Nobody` showing never happened in 1000 ms; on screen: ["Hello, guest", "message hi"');
  expect(error!.code).toBe("ETIMEDOUT");
  expect(took).toBeGreaterThanOrEqual(990);
  expect(took).toBeLessThan(2500);
  await expect(() => app.waitFor("Hello, guest", { state: "gone", timeout: 100 })).rejects.toThrow(
    '`Hello, guest` gone never happened in 100 ms; on screen: ["Hello, guest", "message hi"',
  );
});

test("waitFor goes on while a handler holds its answer", async () => {
  const app = await open("./App.tsx", {
    clock: {},
    host: {
      handlers: {
        // Answers once the app shows what comes 100 ms after it asked.
        profile: async () => {
          while (!app.shows("asked")) await later(5);
          return { name: "Ada" };
        },
      },
    },
  });
  await app.press("Ask later");
  const started = Date.now();
  await app.waitFor("answer Ada");
  // In a moment: a wait that stood still for the answer would take 2 s.
  expect(Date.now() - started).toBeLessThan(1500);
});

test("the URLs the app opens are recorded, not opened", async () => {
  const app = await open("./App.tsx");
  expect(app.openedUrls()).toEqual([]);
  await app.press("Open");
  expect(app.shows("opened true")).toBe(true);
  await app.press("text:the guide");
  expect(app.openedUrls()).toEqual(["https://example.com/help", "mailto:guide@example.com"]);
});

test("the URLs the test fails to open report that they did not open", async () => {
  const app = await open("./App.tsx");
  await app.failOpenUrls("https://example.com/*");
  await app.press("Open");
  expect(app.shows("opened false")).toBe(true);
  expect(app.openedUrls()).toEqual(["https://example.com/help"]);
});
