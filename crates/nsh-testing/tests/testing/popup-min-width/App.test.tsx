// A Select's popup is as wide as its trigger, whatever smaller minimum the app gives it and however.
import { open, test } from "nsh/test";

const KINDS = [
  "nothing",
  "a class",
  "a style",
  "a list of styles",
  "a class that changes",
  "a style that changes",
];

for (const kind of KINDS) {
  test(`its minimum from ${kind}`, async () => {
    const app = await open("./App.tsx", { platform: "linux", host: { params: { kind } } } as never);
    const wide = (width: number) => app.waitUntil(() => app.layout("role:listbox")?.width === width);
    await wide(160);
    let on = "off";
    for (const next of ["on", "off", "on"]) {
      for (const [id, width] of [["wider", 240], ["wider", 320], ["narrower", 240], ["narrower", 160]] as const) {
        await app.press(`id:${id}`);
        await app.waitFor(`Trigger ${width}, ${on}`);
        await wide(width);
      }
      on = next;
      await app.press("id:change");
      await app.waitFor(`Trigger 160, ${on}`);
      await wide(160);
    }
  });
}
