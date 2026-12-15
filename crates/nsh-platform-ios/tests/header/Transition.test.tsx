import { open, test } from "nsh/test";

test("matched bar buttons keep their own keys and handlers across a push and pop", async () => {
  const app = await open("./Transition.tsx");
  await app.press("id:edit");
  await app.waitFor("text:Showing: Editor");
  await app.press("id:done");
  await app.waitFor("text:Showing: Profile");
  await app.press("id:edit");
  await app.waitFor("text:Showing: Editor");
});
