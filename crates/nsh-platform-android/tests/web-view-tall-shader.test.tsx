// Run with --target android: a shader effect's picture larger than the GPU's largest texture is not taken
// (`Pictures.tooLarge`). A web view drawn into one ended the app, so "drawn" never showed.
import { open, test } from "nsh/test";

for (const [what, title] of [
  ["page", "a web view taller than a texture is shown in a shader effect that reads it"],
  ["effect", "a short web view is shown in a shader effect taller than a texture"],
] as const) {
  test(title, async () => {
    const app = await open("./WebViewTallShader.tsx");
    await app.press(`id:${what}`);
    await app.waitFor("text:drawn", { timeout: 20_000 });
  });
}
