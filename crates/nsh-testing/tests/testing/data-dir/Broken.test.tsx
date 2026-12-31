import { open, test } from "nsh/test";

// Fails with the app's error, which names its data directory.
test("opens", async () => {
  await open("./Broken.tsx");
});
