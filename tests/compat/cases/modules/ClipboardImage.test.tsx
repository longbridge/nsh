import { expect, open, test } from "nsh/test";

test("clipboardImage reads the image the app copied, until a text replaces it", async () => {
  const app = await open("./App.tsx");
  expect(app.clipboardImage()).toBe(null);
  await app.press("id:case-mod-clipboard");
  await app.press("id:copy-image");
  const image = app.clipboardImage();
  expect(image?.url.startsWith("data:image/png;base64,")).toBe(true);
  expect(image?.size).toEqual({ width: 1, height: 1 });
  await app.press("id:copy-html");
  expect(app.clipboardImage()).toBe(null);
});
