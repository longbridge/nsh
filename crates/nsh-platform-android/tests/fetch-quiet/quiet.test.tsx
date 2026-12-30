// Run by run.py, which answers the requests.
import { open, test } from "nsh/test";

test("only the head of a response has a deadline", async () => {
  const app = await open("./App.tsx", { network: "live" });
  // The body is quiet for longer than the head may take.
  await app.waitFor("text:/quiet before after", { timeout: 80_000 });
  await app.waitFor("text:/silent failed after a minute", { timeout: 5_000 });
}, 100_000);
