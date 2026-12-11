import { expect, open, test } from "nsh/test";

test("clipping only the range leaves the slider focus and value geometry intact", async () => {
  const app = await open("./App.tsx", { platform: "macos", width: 1060, height: 330 });
  const labels = ["A thumb", "B thumb", "C thumb"];
  for (const name of labels) {
    const before = app.layout(`label:${name}`)!;
    expect(app.accessibility(`label:${name}`)!.value).toBe("55");
    await app.keyboard.press("tab");
    await app.keyboard.press("right");
    expect(app.accessibility(`label:${name}`)!.value).toBe("56");
    expect(app.layout(`label:${name}`)!.x).toBeGreaterThan(before.x);
  }
});
