// Run with --target android (API 31+): `backdropFilter` filters the colors behind a view, with a blur and without one
// (`Backdrop.setFilters`). Only its blur was drawn.
import { type App, open, test } from "nsh/test";
import { middles } from "./pixels";

const GRAY = [54, 54, 54], CYAN = [0, 255, 255], DIM = [128, 0, 0], RED = [255, 0, 0];

async function shows(app: App, id: string, color: number[]) {
  const [shown] = await middles(app, [id]);
  if (shown.some((c, i) => Math.abs(c - color[i]) > 3)) throw new Error(`${id} shows ${shown}, not ${color}`);
}

test("a backdrop filter changes the colors behind the view", async () => {
  const app = await open("./BackdropColors.tsx");
  await app.wait(300);
  await shows(app, "gray", GRAY);
  await shows(app, "invert", CYAN);
  await shows(app, "dim", DIM);
  await shows(app, "blurred", GRAY);
});

test("a blur over a view that filters colors shows them filtered", async () => {
  const app = await open("./BackdropColors.tsx");
  await app.wait(300);
  await shows(app, "stacked", CYAN);
});

test("a color filter comes and goes", async () => {
  const app = await open("./BackdropColors.tsx");
  await app.wait(300);
  await shows(app, "switched", CYAN);
  await app.press("id:switch");
  await app.wait(300);
  await shows(app, "switched", RED);
  await app.press("id:switch");
  await app.wait(300);
  await shows(app, "switched", CYAN);
});
