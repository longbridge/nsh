// The cursor comes into view below a node view: the app's component renders
// a commit after its node is placed, and its height moves the cursor down.
import { expect, open, test } from "nsh/test";

for (const name of ["own", "page"]) {
  test(`the cursor shows below a node view that comes or grows (${name})`, async () => {
    const app = await open("./fixtures/rich-editor-scroll-after-node-view.tsx");
    await app.waitFor(`text:${name} 0`);
    for (const change of ["insert", "grow"]) {
      await app.press(`id:${change}-${name}`);
      await app.wait(50);
      const { y, clipped } = app.layout(`text:after ${name}`);
      expect({ change, y, clipped }).toEqual({ change, y, clipped: false });
    }
  });
}
