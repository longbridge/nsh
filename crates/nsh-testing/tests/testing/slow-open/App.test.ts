// Run where an app takes 400 ms to open and then fails, in its build or in
// its platform host's start: that is no part of the 200 ms a test has.
import { expect, open, test } from "nsh/test";

test("opening an app does not count", async () => {
  await expect(open("./App.tsx")).rejects.toThrow("no such device");
}, 200);

test("two at once do not count twice", async () => {
  await Promise.allSettled([open("./App.tsx"), open("./App.tsx")]);
  await new Promise((resolve) => setTimeout(resolve, 60_000));
}, 200);
