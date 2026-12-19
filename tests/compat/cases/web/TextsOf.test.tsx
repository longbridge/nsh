import { expect, open, test } from "nsh/test";

test("textsOf reads the text content of each match", async () => {
  const app = await open("./App.tsx");
  // A case's button holds no text; a selector matching none reads none.
  expect(app.textsOf("id:case-web-url")).toEqual([""]);
  expect(app.textsOf("id:no-such-view")).toEqual([]);
});
