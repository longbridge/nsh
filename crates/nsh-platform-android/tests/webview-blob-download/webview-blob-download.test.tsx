// Run with --target android: a file the page made reaches `onDownload` with its name and bytes, as on iOS, macOS,
// Linux and Windows, though the page may not fetch its URL and revoked it.
import { open, test } from "nsh/test";

test("a page's blob: downloads are written with their bytes", async () => {
  const app = await open("./App.tsx");
  await app.waitFor("text:/finished report.bin 1300000 page 7173/", { timeout: 15000 });
  await app.waitFor("text:/finished again.bin 1300000 page 7173/", { timeout: 15000 });
  await app.waitFor("text:/finished empty.txt 0 page 7/", { timeout: 10000 });
  await app.waitFor("text:/finished note.txt 5 page 4367/", { timeout: 10000 });
  await app.waitFor("text:/finished onclick.txt 5 page 48627/", { timeout: 10000 });
});

test("a download ends with the page that holds its file", async () => {
  const app = await open("./PageLeft.tsx");
  // A page can go without answering: the read then fails after its 60 seconds.
  await app.waitFor("text:/failed - .*page/", { timeout: 70000 });
  await app.waitFor("text:/finished 5 5/", { timeout: 10000 });
});
