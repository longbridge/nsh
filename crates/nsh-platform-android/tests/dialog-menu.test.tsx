// Run with --target android: Back reaches the dialog's window, not the activity's.
import { expect, open, test } from "nsh/test";

for (const name of ["dialog", "sheet"]) {
  test(`back closes a menu open in a ${name}, then the ${name}`, async () => {
    const app = await open("./DialogMenu.tsx");
    await app.press(`Open ${name}`);
    await app.press(`Open ${name} menu`);
    await app.waitFor(`In ${name} menu`);
    await app.back();
    await app.waitFor(`In ${name} menu`, { state: "gone" });
    expect(app.shows(`Open ${name} menu`)).toBe(true);
    await app.back();
    await app.waitFor(`Open ${name} menu`, { state: "gone" });
  });
}
