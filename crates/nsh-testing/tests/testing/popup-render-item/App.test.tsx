// A list's popup is as wide as its items and its sections' headers are drawn, also when the app gives it a renderItem
// or a renderGroup while it is open, or takes it back.
import { open, test } from "nsh/test";

for (const kind of ["Select", "Combobox"]) for (const drawn of ["items", "headers"]) {
  test(`what draws the ${drawn} of a ${kind} comes and goes`, async () => {
    const app = await open("./App.tsx", { platform: "linux", host: { params: { kind, drawn } } } as never);
    const wide = (width: number) => app.waitUntil(() => app.layout("role:listbox")?.width === width);
    await wide(160);
    for (const [at, width] of [[1, 200], [0, 160], [2, 300], [0, 160], [1, 200]] as const) {
      await app.press(`id:draw ${at}`);
      await app.waitFor(`Drawing ${at}`);
      await wide(width);
    }
  });
}
