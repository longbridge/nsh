// What is no `Error`, thrown: on QuickJS only (ts-lite throws errors).
import { expect, test } from "nsh/test";

test("a string thrown is no Error", () => {
  expect(() => {
    throw "a string";
  }).not.toThrow(Error);
});

test("an object a promise rejects with is matched", async () => {
  await expect(Promise.reject({ code: "E_PLAIN" })).rejects.toMatchObject({ code: "E_PLAIN" });
});
