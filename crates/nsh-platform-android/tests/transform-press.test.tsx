// Run with --target android: `nsh test` acts on a view where it draws, through its transforms and those around it.
import { open, test } from "nsh/test";

for (const id of ["small", "turned", "inside"]) {
  test(`a press on a transformed view lands on it (${id})`, async () => {
    const app = await open("./TransformPress.tsx");
    await app.press(`id:${id}`);
    await app.waitFor(`text:last: ${id}`);
  });
}

test("a press on a text in a scaled view lands on it", async () => {
  const app = await open("./TransformPress.tsx");
  await app.press("text:words");
  await app.waitFor("text:last: inside");
});
