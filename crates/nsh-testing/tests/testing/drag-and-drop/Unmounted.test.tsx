import { expect, open, test } from "nsh/test";

test("a page that comes during the drag, its source gone with the last, takes it", async () => {
  const app = await open("./Switched.tsx", { platform: "macos", width: 400, height: 600 });
  await app.dragAndHold("id:source", "id:first");
  await app.waitFor("Heard: enter");
  await app.drop();
  await app.waitFor("Heard: enter drop 1");
});

for (const [source, value] of [["garbage", 1], ["kept", 2]] as const) {
  test(`a drag goes on without its source: ${source}`, async () => {
    const app = await open("./Unmounted.tsx", { platform: "macos", width: 400, height: 600 });
    await app.dragAndHold(`id:${source}`, "id:target");
    await app.waitFor("Churned");
    expect(app.layout(`id:${source}`) == null).toBe(true);
    expect(app.shows("Moving")).toBe(false);
    await app.drop();
    await app.waitFor(`Heard: enter drop ${value}`);
  });

  test(`Escape still cancels it: ${source}`, async () => {
    const app = await open("./Unmounted.tsx", { platform: "macos", width: 400, height: 600 });
    await app.dragAndHold(`id:${source}`, "id:target");
    await app.waitFor("Churned");
    await app.keyboard.press("escape");
    await app.drop();
    await app.waitFor("Heard: enter leave");
    expect(app.shows("drop")).toBe(false);
  });
}
