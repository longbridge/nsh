import { Image } from "nsh";
import { expect, open, test } from "nsh/test";

test("without a page host, calls reject", async () => {
  const app = await open("./App.tsx");
  expect(app.shows("text:available: false")).toBe(true);
  await app.press("label:echo");
  await app.waitFor("text:/result: rejected: ERR_FEATURE_UNAVAILABLE_ON_PLATFORM /");
});

test("a module's stand-in does not make the test an embedding app", async () => {
  const app = await open("./App.tsx", { modules: { nsh: { "Image.prefetch": async () => true } } });
  expect(app.shows("text:available: false")).toBe(true);
  await app.press("label:echo");
  await app.waitFor("text:/result: rejected: ERR_FEATURE_UNAVAILABLE_ON_PLATFORM /");
});

test("what a module's stand-in throws reaches the app as it is", async () => {
  const session = { code: "SESSION_EXPIRED", message: "the session is over" };
  const thrown = [Object.assign(new RangeError(session.message), { code: session.code }), session];
  const app = await open("./App.tsx", {
    modules: {
      nsh: {
        "Image.prefetch": () => {
          throw thrown.shift();
        },
      },
    },
  });
  await app.press("label:prefetch");
  await app.waitFor("text:result: rejected: RangeError: the session is over SESSION_EXPIRED");
  await app.press("label:prefetch");
  await app.waitFor("text:result: rejected: [object Object] SESSION_EXPIRED");
});

test("what a stand-in's native call rejects with reaches the app as an error", async () => {
  const load = () => Image.getSize("https://example.com/a.png");
  const app = await open("./App.tsx", { modules: { nsh: { "Image.prefetch": load } } });
  await app.press("label:prefetch");
  await app.waitFor("text:result: rejected: Error: headless runs load no images -");
});

test("without a page host, posts are dropped", async () => {
  const app = await open("./App.tsx");
  await app.press("label:post other");
  await app.waitFor("text:result: posted");
});
