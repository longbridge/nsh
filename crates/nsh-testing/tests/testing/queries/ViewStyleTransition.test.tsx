import { expect, open, test } from "nsh/test";

test("viewStyle reports resolved transition metadata and omits it when unset", async () => {
  const app = await open("./ViewStyleTransition.tsx");

  const plain = app.viewStyle("id:plain")!;
  expect(plain.transitionDuration).toBeUndefined();
  expect(plain.transitionDelay).toBeUndefined();
  expect(plain.transitionTimingFunction).toBeUndefined();
  expect(plain.transitionProperty).toBeUndefined();

  expect(app.viewStyle("id:dynamic")).toMatchObject({
    transitionDuration: 140,
    transitionDelay: 25,
    transitionTimingFunction: "cubic-bezier(0.2, 0, 0, 1)",
    transitionProperty: "opacity, transform",
  });

  expect(app.viewStyle("id:tailwind-spring")).toMatchObject({
    transitionDuration: 150,
    transitionDelay: 0,
    transitionTimingFunction: "spring(620, 36, 1)",
    transitionProperty: "transform",
  });

  expect(app.viewStyle("id:groups")).toMatchObject({
    transitionDuration: 200,
    transitionDelay: 0,
    transitionTimingFunction: "cubic-bezier(0, 0, 1, 1)",
    transitionProperty: "colors, shadow, shape, clip-path, mask-image, filter",
  });

  await app.press("id:to-spring");
  expect(app.viewStyle("id:dynamic")).toMatchObject({
    transitionDuration: 0,
    transitionDelay: 40,
    transitionTimingFunction: "spring(620, 36, 1.5)",
    transitionProperty: "all",
  });

  await app.press("id:to-none-prop");
  expect(app.viewStyle("id:dynamic")).toMatchObject({
    transitionDuration: 0,
    transitionDelay: 0,
    transitionTimingFunction: "cubic-bezier(0.25, 0.1, 0.25, 1)",
    transitionProperty: "none",
  });

  await app.press("id:to-cleared");
  const cleared = app.viewStyle("id:dynamic")!;
  expect(cleared.transitionDuration).toBeUndefined();
  expect(cleared.transitionDelay).toBeUndefined();
  expect(cleared.transitionTimingFunction).toBeUndefined();
  expect(cleared.transitionProperty).toBeUndefined();
});
