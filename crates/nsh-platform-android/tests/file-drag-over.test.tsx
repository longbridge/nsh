// Run with --target android: what a drop destination hears of a drag of files. It is let go at the middle of the
// destination, (100, 50) in it and (150, 90) in the root.
import { open, test } from "nsh/test";

test("a drag of files tells where it is in its destination", async () => {
  const app = await open("./FileDragOver.tsx");
  await app.waitFor("id:target");
  await app.dropFiles("id:target", ["file:///sdcard/a.png"]);
  await app.waitFor("text:enter; over 100,50 page 150,90 keys false; drop page 150,90; leave");
});
