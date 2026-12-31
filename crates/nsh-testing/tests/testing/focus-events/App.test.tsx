import { type App, expect, open, test } from "nsh/test";

// A step on a field takes the focus from a view that has the keyboard's as
// Tab does: the view hears that it lost it, and that it is back (#8660).
const steps: Record<string, (app: App) => Promise<unknown>> = {
  tab: (app) => app.keyboard.press("tab"),
  type: (app) => app.type("id:field", "x"),
  clear: (app) => app.clear("id:field"),
  paste: (app) => app.paste("id:field", { text: "x" }),
  compose: (app) => app.compose("id:field", "x"),
};

for (const [name, step] of Object.entries(steps)) {
  test(`${name} moves the focus from a view to a field and back`, async () => {
    const app = await open("./App.tsx", { platform: "macos" });
    const events = () => app.texts("id:events").join("").split(", ");
    const count = (event: string) => events().filter((e) => e === event).length;
    await app.keyboard.press("tab");
    expect(count("list focus")).toBe(1);
    expect(count("list focus in")).toBe(1);

    await step(app);
    expect(count("list blur")).toBe(1);
    expect(count("list focus out")).toBe(1);
    expect(count("field focus")).toBe(1);

    await app.keyboard.press("shift+tab");
    expect(count("field blur")).toBe(1);
    expect(count("list focus")).toBe(2);
    expect(count("list focus in")).toBe(2);
  });
}
