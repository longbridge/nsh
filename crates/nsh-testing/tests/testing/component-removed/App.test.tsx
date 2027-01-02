import { open, test } from "nsh/test";

test("closing the focused tab gives the focus to the one selected instead", async () => {
  const app = await open("./App.tsx", { platform: "macos" });
  await app.press("id:start");
  await app.waitFor("Focused: b");
  await app.press("id:close");
  await app.waitFor("Focused: c");
  await app.press("id:close");
  await app.waitFor("Focused: a");
});

test("a tab taken away and put back is its group's stop again", async () => {
  const app = await open("./Cached.tsx", { platform: "macos" });
  await app.press("id:focus-kept");
  await app.waitFor("Focused: kept");
  // Away, it leaves the stop to the other tab.
  await app.press("id:toggle");
  await app.press("id:focus-other");
  await app.waitFor("Focused: other");
  // Back, it is the group's stop again, as the selected tab, once the focus
  // is on none of them.
  await app.press("id:toggle-other");
  await app.press("id:toggle-other");
  await app.press("id:toggle");
  await app.waitFor("tab kept");
  await app.press("id:focus-kept");
  await app.waitFor("Focused: kept");
});

test("a menu's keys pass over an item taken out while it is open", async () => {
  const app = await open("./Menu.tsx", { platform: "macos" });
  await app.press("id:menu");
  await app.waitFor("last");
  await app.keyboard.press("down");
  await app.keyboard.press("enter");
  await app.waitUntil(() => !app.shows("removed"));
  await app.keyboard.press("down");
  await app.keyboard.press("enter");
  await app.waitFor("Picked: last");
});

test("a toolbar whose first button went takes the focus on the next", async () => {
  const app = await open("./Toolbar.tsx", { platform: "macos" });
  await app.press("id:hide");
  await app.waitUntil(() => !app.shows("button first"));
  await app.press("id:focus");
  await app.waitFor("Focused: second");
});

test("a menu opened again on its way out goes on from the item the key asked for", async () => {
  for (const [keys, name] of [
    [["up"], "last"],
    [["up", "up"], "middle"],
    [["down"], "first"],
    [["down", "down"], "middle"],
  ] as const) {
    const app = await open("./Reopened.tsx", { platform: "macos", clock: {} });
    await app.keyboard.press("tab");
    await app.keyboard.press("up");
    await app.waitFor("item last");
    await app.keyboard.press("escape");
    // Still there, fading out.
    await app.clock!.runFor(50);
    for (const key of keys) await app.keyboard.press(key);
    await app.keyboard.press("enter");
    await app.waitFor(`Picked: ${name}`);
  }
});

test("items made anew in an open menu take no focus once the keys moved on", async () => {
  const app = await open("./Refreshed.tsx", { platform: "macos" });
  await app.keyboard.press("tab");
  for (const key of ["down", "down", "enter"]) await app.keyboard.press(key);
  await app.waitFor("Picks: middle");
  // None of the new items has the focus: the keys start from the first.
  for (const key of ["down", "enter"]) await app.keyboard.press(key);
  await app.waitFor("Picks: middle first");
});

test("items that load after a key opened a menu leave the focus in its filter", async () => {
  const app = await open("./Loading.tsx", { platform: "macos", clock: {} });
  await app.keyboard.press("tab");
  await app.keyboard.press("up");
  await app.type("id:filter", "a");
  await app.clock!.runFor(600);
  await app.waitFor("item last");
  await app.keyboard.press("b");
  await app.waitFor("Filter: ab");
});

test("items that load after a menu opened again leave the focus in its filter", async () => {
  const app = await open("./Loading.tsx", { platform: "macos", clock: {} });
  await app.keyboard.press("tab");
  await app.keyboard.press("up");
  await app.clock!.runFor(600);
  await app.waitFor("item last");
  await app.keyboard.press("escape");
  await app.clock!.runFor(50);
  await app.keyboard.press("up");
  await app.type("id:filter", "a");
  await app.clock!.runFor(600);
  await app.waitFor("item last");
  await app.keyboard.press("b");
  await app.waitFor("Filter: ab");
});

test("a menu's keys pass over items that left together in a view the app keeps", async () => {
  const app = await open("./Results.tsx", { platform: "macos" });
  await app.keyboard.press("tab");
  await app.keyboard.press("down");
  await app.waitFor("Focused: first");
  await app.press("id:toggle");
  await app.waitUntil(() => !app.shows("item first"));
  // No item is left: the focus stays, and the keys are on none.
  await app.keyboard.press("down");
  await app.waitFor("Focused: toggle");
  await app.press("id:toggle");
  await app.waitFor("item first");
  await app.keyboard.press("down");
  await app.waitFor("Focused: first");
  await app.keyboard.press("down");
  await app.waitFor("Focused: last");
});

test("a menu opened again while its items are out focuses the first once they are back", async () => {
  const app = await open("./Results.tsx", { platform: "macos", clock: {} });
  await app.press("id:fade");
  await app.keyboard.press("tab");
  await app.keyboard.press("down");
  await app.waitFor("Focused: first");
  await app.press("id:toggle");
  await app.waitUntil(() => !app.shows("item first"));
  await app.keyboard.press("escape");
  // Still there, fading out.
  await app.clock!.runFor(50);
  await app.keyboard.press("down");
  await app.clock!.runFor(600);
  await app.press("id:toggle");
  await app.waitFor("item first");
  await app.waitFor("Focused: first");
});

test("items the app keeps from one opening to the next take the focus and the keys", async () => {
  const app = await open("./Results.tsx", { platform: "macos" });
  await app.keyboard.press("tab");
  await app.keyboard.press("down");
  await app.waitFor("Focused: first");
  await app.keyboard.press("down");
  await app.waitFor("Focused: last");
  await app.keyboard.press("escape");
  await app.waitUntil(() => !app.shows("item first"));
  await app.keyboard.press("down");
  await app.waitFor("Focused: first");
  await app.keyboard.press("down");
  await app.waitFor("Focused: last");
});

test("a menu opened by a key while the items it keeps are out focuses the first once they are back", async () => {
  const app = await open("./Results.tsx", { platform: "macos" });
  await app.keyboard.press("tab");
  await app.keyboard.press("down");
  await app.waitFor("Focused: first");
  await app.press("id:toggle");
  await app.waitUntil(() => !app.shows("item first"));
  await app.keyboard.press("escape");
  await app.waitUntil(() => !app.shows("toggle"));
  await app.keyboard.press("down");
  await app.waitFor("toggle");
  await app.press("id:toggle");
  await app.waitFor("item first");
  await app.waitFor("Focused: first");
});
