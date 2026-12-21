// A computed made by a listener follows its signal after the listener's view
// is gone, as headless (#7160). Run with
// `nsh test crates/nsh-platform-web/tests/listener-owner --target web`.
import { open, test } from "nsh/test";

for (const id of ["kept", "gone"]) {
  test(`a computed made by the ${id} button follows its signal`, async () => {
    const app = await open("./App.tsx");
    await app.press(`id:${id}`);
    await app.waitFor("rows=1");
    await app.press("id:add");
    await app.waitFor("rows=2");
  });
}

test("a listener's failure still reaches its error boundary", async () => {
  const app = await open("./App.tsx");
  await app.press("id:throw");
  await app.waitFor("text:failed: press failed");
});
