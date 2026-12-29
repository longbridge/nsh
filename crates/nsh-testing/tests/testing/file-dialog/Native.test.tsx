import { expect, open, test } from "nsh/test";
import { fileURLToPath } from "url";

const fixtureDir = fileURLToPath(new URL(".", import.meta.url)).replace(/[\\/]+$/, "");

test("onOpenDialog intercepts Rust file_dialog() calls", async () => {
  const app = await open("./NativeApp.tsx", { platform: "macos" });

  await app.onOpenDialog([fixtureDir]);
  await app.press("Pick Native Folder");
  await app.waitFor(`text:picked: ${fixtureDir}`);

  expect(app.fileRequests()).toEqual([
    {
      kind: "openFolder",
      title: null,
      buttonLabel: "Open",
      directory: null,
      fileName: null,
      filters: [],
      path: null,
    },
  ]);
});
