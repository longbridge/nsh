import { expect, open, test } from "nsh/test";

test("the page's host answers calls", async () => {
  const app = await open("./App.tsx");
  expect(app.shows("text:available: true")).toBe(true);
  await app.press("label:echo");
  await app.waitFor('text:result: {"n":1}');
});

test("a call the host fails rejects with its message", async () => {
  const app = await open("./App.tsx");
  await app.press("label:fail");
  await app.waitFor("text:result: rejected: ERR_NSH_HOST_ERROR boom");
  await app.press("label:big");
  await app.waitFor("text:/result: rejected: .*BigInt/");
});

test("posts reach the page's host's call, its failures dropped", async () => {
  const app = await open("./App.tsx");
  await app.press("label:post fail");
  await app.waitFor("text:result: posted");
  await app.press("label:post note");
  await app.waitFor('text:noted: [{"n":2}]');
});

test("a post of a function the app does not declare throws", async () => {
  const app = await open("./App.tsx");
  await app.press("label:post other");
  await app.waitFor("text:result: threw: ERR_ACCESS_DENIED");
});

test("events sent before the app started reach it in order", async () => {
  const app = await open("./App.tsx");
  await app.waitFor("text:ticks: [1,2]");
});

test("each app gets a host of its own", async () => {
  await open("./App.tsx");
  const second = await open("./App.tsx");
  await second.waitFor("text:ticks: [1,2]");
});

test("a function the app does not declare is refused", async () => {
  const app = await open("./App.tsx");
  await app.press("label:other");
  await app.waitFor("text:/result: rejected: ERR_ACCESS_DENIED /");
});

test("a call the host does not answer times out on the app's clock", async () => {
  const app = await open("./App.tsx", { clock: {} });
  await app.press("label:slow");
  await app.clock!.runFor(900);
  expect(app.shows("text:result: (none)")).toBe(true);
  await app.clock!.runFor(200);
  await app.waitFor("text:/result: rejected: ETIMEDOUT /");
});

test("the host's timers run on the app's clock", async () => {
  const app = await open("./App.tsx", { clock: {} });
  await app.press("label:later");
  await app.clock!.runFor(400);
  expect(app.shows("text:result: (none)")).toBe(true);
  await app.clock!.runFor(200);
  await app.waitFor('text:result: "late"');
});

test("the page's host is asked first about a URL the app opens", async () => {
  const app = await open("./App.tsx");
  // Nothing opens but what the page takes, at once or by a promise.
  await app.failOpenUrls("*");
  await app.press("label:lb home");
  expect(app.shows("text:result: lb://home opened")).toBe(true);
  await app.press("label:lb quote");
  expect(app.shows("text:result: lb://quote opened")).toBe(true);
  // However long the page is busy with it, the press ends with its answer.
  await app.press("label:lb busy");
  expect(app.shows("text:result: lb://busy opened")).toBe(true);
  await app.press("label:web page");
  expect(app.shows("text:result: https://example.com/ did not open")).toBe(true);
  await app.press("label:lb fail");
  expect(app.shows("text:result: lb://fail did not open")).toBe(true);
  expect(app.openedUrls()).toEqual(["lb://home", "lb://quote", "lb://busy", "https://example.com/", "lb://fail"]);
});

test("a URL the page's host does not take opens", async () => {
  const app = await open("./App.tsx");
  await app.press("label:web page");
  expect(app.shows("text:result: https://example.com/ opened")).toBe(true);
  await app.press("label:lb fail");
  expect(app.shows("text:result: lb://fail opened")).toBe(true);
});

test("the page's host decides on a URL on the app's clock", async () => {
  const app = await open("./App.tsx", { clock: {} });
  await app.failOpenUrls("*");
  await app.press("label:lb home");
  expect(app.shows("text:result: lb://home opened")).toBe(true);
  await app.press("label:lb later");
  await app.clock!.runFor(400);
  expect(app.shows("text:result: lb://home opened")).toBe(true);
  await app.clock!.runFor(200);
  await app.waitFor("text:result: lb://later opened");
});

test("a module's stand-in leaves the calls to the page's host", async () => {
  const app = await open("./App.tsx", { modules: { nsh: { "Image.prefetch": async () => true } } });
  expect(app.shows("text:available: true")).toBe(true);
  await app.press("label:echo");
  await app.waitFor('text:result: {"n":1}');
});
