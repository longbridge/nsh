// LOCAL BENCH ONLY (T-J0194): keeps the gallery open while the host's
// NSH_RESIZE_BENCH driver resizes the window.
import { open, test } from "nsh/test";

test("resize", async () => {
  const app = await open("App.tsx");
  await new Promise((r) => setTimeout(r, 27000));
});
