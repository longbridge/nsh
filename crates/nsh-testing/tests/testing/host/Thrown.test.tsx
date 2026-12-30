// What is no `Error`, thrown: on QuickJS only (ts-lite throws errors).
import { open, test } from "nsh/test";

test("an object a module's stand-in throws reaches the app as it is", async () => {
  const app = await open("./App.tsx", {
    modules: {
      nsh: {
        "Image.prefetch": () => {
          throw { code: "SESSION_EXPIRED", message: "the session is over" };
        },
      },
    },
  });
  await app.press("label:prefetch");
  await app.waitFor("text:result: rejected: [object Object] SESSION_EXPIRED");
});
