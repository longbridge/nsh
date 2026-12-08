// `open`'s cookies on the web: the page's requests carry them to the app's
// own server, its scripts cannot read them (`HttpOnly`), and an app opened
// without them has none. In Chrome only (`--target web`), with `backend.py`
// listening on 127.0.0.1:47790.
import { expect, open, test } from "nsh/test";

test("the page's requests carry open's cookies, which its scripts cannot read", async () => {
  const app = await open("./App.tsx", { cookies: { sid: "alice" }, network: "live" });
  await app.waitFor("Server saw: sid=alice", { timeout: 10_000 });
  expect(app.shows("Script sees: none")).toBe(true);
});

test("an app opened without cookies has none", async () => {
  const app = await open("./App.tsx", { network: "live" });
  await app.waitFor("Server saw: none", { timeout: 10_000 });
});
