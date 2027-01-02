// Keys typed while the app is busy sending a draft (#9570) land before its
// empty text does: they stay, without what was sent, and can be undone.
import { expect, open, test } from "nsh/test";

test("keys typed before a sent draft is emptied go into the next one", async () => {
  const app = await open("./SentDraft.tsx");
  await app.type("id:draft", "one\ntw");
  await app.waitFor("Sent: one");
  await app.waitFor("Draft: tw");
  await app.waitUntil(() => app.value("id:draft") === "tw");
  // The caret is where the user types.
  await app.keyboard.press("o");
  await app.waitFor("Draft: two");
  // Undo takes back what was typed since, and never brings back what was sent.
  await app.keyboard.press("mod+z");
  await app.waitFor("Draft: tw");
  await app.keyboard.press("mod+z");
  await app.wait(100);
  expect(app.value("id:draft")).toBe("tw");
  await app.keyboard.press("mod+shift+z");
  await app.waitFor("Draft: two");
  await app.keyboard.press("Enter");
  await app.waitFor("Sent: one|two");
  await app.waitUntil(() => app.value("id:draft") === "");
});

test("a key typed inside a text the app adds to keeps the caret there", async () => {
  const app = await open("./SentDraft.tsx");
  await app.type("id:marked", "ab");
  await app.waitFor("Marked: ab");
  await app.keyboard.press("Left");
  await app.keyboard.press("Enter");
  // The app is busy by now, and writes its text after this key.
  await app.wait(300);
  await app.keyboard.press("x");
  await app.waitFor("Marked: axb[m]");
  await app.waitUntil(() => app.value("id:marked") === "axb[m]");
  await app.keyboard.press("y");
  await app.waitFor("Marked: axyb[m]");
});
