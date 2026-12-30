// Run with --target android: a dialog is a window of its own, and Android tells a drag to the window under it.
import { open, test } from "nsh/test";

test("files dropped in a dialog reach the view in it", async () => {
  const app = await open("./ModalFileDrop.tsx");
  await app.waitFor("id:target");
  await app.dropFiles("id:target", ["file:///sdcard/a.png"]);
  await app.waitFor("text:heard: enter over 100,100 drop 1 image/png leave");
});
