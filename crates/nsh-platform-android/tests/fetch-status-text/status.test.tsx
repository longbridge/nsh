// Run by run.py, which answers the requests.
import { open, test } from "nsh/test";

test("a response has the reason of its status line", async () => {
  const app = await open("./App.tsx", { network: "live" });
  await app.waitFor("200 [OK] | 404 [Not Found] | 422 [Card declined] | 200 [After a redirect] | 500 []");
});
