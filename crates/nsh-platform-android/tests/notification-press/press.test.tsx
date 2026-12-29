// Run by run.py, which presses the first row's notification in the shade.
import { open, test } from "nsh/test";

test("a pressed notification reports its own id, not that of a similar one", async () => {
  const app = await open("./App.tsx");
  await app.waitFor("both shown", { timeout: 20_000 });
  await app.waitFor("text:/^pressed/", { timeout: 20_000 });
  await app.waitFor("pressed row-1O");
});
