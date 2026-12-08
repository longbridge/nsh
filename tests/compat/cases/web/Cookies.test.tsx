// `open`'s `cookies` are the web page's (`--target web`): anywhere else, as in
// a headless run, `open` rejects them.
import { expect, open, test } from "nsh/test";

test("cookies are refused where there is no web page", async () => {
  await expect(() => open("./App.tsx", { cookies: { sid: "alice" } })).rejects.toMatchObject({
    code: "ERR_NSH_TEST_UNSUPPORTED",
  });
  await expect(() => open("./App.tsx", { cookies: { sid: "alice" } })).rejects.toThrow("--target web");
});
