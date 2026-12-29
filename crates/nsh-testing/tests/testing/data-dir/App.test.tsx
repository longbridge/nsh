import { type App, expect, open, test } from "nsh/test";

/** The path the app shows as its data directory. */
const dataDir = (app: App) =>
  app
    .texts()
    .find((text) => text.startsWith("data "))!
    .slice("data ".length);

for (const platform of ["ios", "macos"] as const) {
  test(`an app keeps files in its data directory on ${platform}`, async () => {
    const app = await open("./App.tsx", { platform });
    await app.waitFor("text:found empty");
    await app.press("Save");
    await app.waitFor("text:saved Milk");
  });
}

test("an image in the data directory is granted", async () => {
  const app = await open("./App.tsx");
  await app.press("Show");
  // Past the grant: headless runs answer every image so.
  await app.waitFor("text:picture headless runs load no images");
});

test("apps open at once have a directory each", async () => {
  const first = await open("./App.tsx");
  const second = await open("./App.tsx");
  expect(dataDir(first)).not.toBe(dataDir(second));
  await first.press("Save");
  await first.waitFor("text:saved Milk");
  const third = await open("./App.tsx");
  await third.waitFor("text:found empty");
});

test("the web has no data directory", async () => {
  const app = await open("./App.tsx", { platform: "web" });
  expect(dataDir(app)).toBe("null");
  await app.press("Save");
  await app.waitFor("text:saved ERR_FEATURE_UNAVAILABLE_ON_PLATFORM");
});
