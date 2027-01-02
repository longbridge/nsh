// Run with --target android. A finger held on the text of an image that the
// app draws in a link selects nothing: it opens the link's menu, or is the
// long press of a view closer to it.
import { expect, open, test } from "nsh/test";

for (const id of ["plain", "inert"]) {
  test(`a hold on a linked image opens the menu of its link (${id})`, async () => {
    const app = await open("./LinkedText.tsx");
    await app.longPress(`id:${id}`);
    await app.chooseMenuItem("Share link");
    await app.waitFor("text:Heard: share");
  });
}

for (const id of ["own", "card", "both"]) {
  test(`a hold on a view that listens to long presses is its own (${id})`, async () => {
    const app = await open("./LinkedText.tsx");
    await app.longPress(`id:${id}`);
    await app.waitFor(`text:/${id}$/`);
    await app.wait(500);
    expect(app.shows(`text:Heard: ${id}`)).toBe(true);
    await expect(() => app.closeMenu()).rejects.toThrow();
  });
}

for (const id of ["own", "card", "inert"]) {
  test(`a tap on a view that takes none opens the link (${id})`, async () => {
    const app = await open("./LinkedText.tsx");
    await app.press(`id:${id}`);
    await app.waitFor("text:Heard: link");
  });
}
