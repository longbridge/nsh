import { expect, open, test } from "nsh/test";

test("a line number function follows what the lines in view read", async () => {
  const app = await open("./App.tsx");
  const asked = async () => {
    await app.press("id:count");
    await app.wait(100);
    return Number(app.texts().find((t) => t.startsWith("Asked: "))!.slice(7));
  };
  // The numbers from the top, and the lines of the text they stand beside.
  const numbers = () => app.texts().flatMap((t) => /^(\d+)\/\d+$/.exec(t)?.[1] ?? []);
  const lines = () => app.texts().flatMap((t) => /^line (\d+)$/.exec(t)?.[1] ?? []);
  const aligned = (line: string) => {
    expect(lines()).toContain(line);
    expect(numbers()).toEqual(lines());
  };
  await app.waitFor("0/0");
  aligned("0");
  await app.press("id:to-3500");
  await app.waitFor("3500/0");
  await app.press("id:to-6500");
  await app.waitFor("6500/0");
  aligned("6500");
  await app.wait(100);

  // The lines that read this one are gone: nothing asks again.
  const before = await asked();
  await app.press("id:mark-3");
  await app.wait(100);
  expect(await asked()).toBe(before);

  await app.press("id:mark-6");
  await app.waitFor("6500/1");
  aligned("6500");
  // The lines around the view, not the 9 999 of the text.
  expect((await asked()) - before).toBeLessThan(300);

  // Back where the value changed meanwhile.
  await app.press("id:to-3500");
  await app.waitFor("3500/1");
  app.dispose();
});
