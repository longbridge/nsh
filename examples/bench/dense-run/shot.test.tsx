// Local only (T-J0475): screenshots of the dense page's status pills, light and dark.
import { open, test } from "nsh/test";

for (const scheme of ["light", "dark"] as const) {
  test(`pills ${scheme}`, async () => {
    const app = await open("./App.tsx", { width: 900, height: 420, colorScheme: scheme });
    await app.waitUntil(() => app.texts().includes("Running"), 20000);
    await new Promise((r) => setTimeout(r, 800));
    await app.screenshot(`/Users/jason/.noop/work/T-J0475-logs/shot-${scheme}.png`);
  }, 60000);
}
