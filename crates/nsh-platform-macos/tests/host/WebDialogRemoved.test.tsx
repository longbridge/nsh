import { open, test } from "nsh/test";

test("a page's sheet goes with its web view, which JS still holds", async () => {
  const app = await open("./WebDialogRemoved.tsx");
  await app.waitFor("text:heard: ready", { timeout: 20_000 });
  await app.press("id:remove");
  await app.waitFor("text:heard: ready removed false");
});

test("a page whose web view fades away gets no sheet", async () => {
  const app = await open("./WebDialogRemoved.tsx");
  await app.waitFor("text:heard: ready", { timeout: 20_000 });
  await app.press("id:fade");
  // Cancelled at once: a sheet would wait for the user.
  await app.waitFor("text:heard: ready removed false", { timeout: 2000 });
});
