import { expect, open, test } from "nsh/test";

test("textsOf reads the text content of each match", async () => {
  const app = await open("./TextsOf.tsx");
  // One per match, in count's order; a match without text reads "".
  expect(app.count("id:row")).toBe(3);
  expect(app.textsOf("id:row")).toEqual(["AlphaBeta", "Gamma", ""]);
  expect(app.textsOf("id:nothing")).toEqual([]);
  // Nested texts and a span that takes presses are in their text's characters.
  expect(app.textsOf("id:paragraph")).toEqual(["See bold and more here"]);
  expect(app.textsOf("text:more")).toEqual(["more"]);
  // An inline view's text stands where it is in the text.
  expect(app.textsOf("id:inline")).toEqual(["abc"]);
  // What `visibility: hidden` hides is read, as DOM's textContent reads it.
  expect(app.texts()).not.toContain("Ghost");
  expect(app.textsOf("id:box")).toEqual(["ShownGhostabc"]);
  // Nothing is trimmed, and a label is no text.
  expect(app.textsOf("id:spaced")).toEqual(["  padded  "]);
  expect(app.textsOf("id:labelled")).toEqual(["Body"]);
  // An input's text is its value, not text content.
  expect(app.textsOf("id:form")).toEqual(["Name"]);
  expect(app.value("id:field")).toBe("typed");
});
