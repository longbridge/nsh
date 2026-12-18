import { expect, open, test } from "nsh/test";

test("a native component's name and last props are read, and its events emitted", async () => {
  const app = await open("./NativeComponent.tsx");
  expect(app.nativeProps("id:wifi")).toEqual({
    name: "acme.toggle",
    props: { checked: false, title: "Wi-Fi" },
  });
  expect(app.nativeProps("id:missing")).toBeNull();
  await app.nativeEvent("id:wifi", "change", { checked: true });
  expect(app.shows("text:on")).toBe(true);
  expect(app.nativeProps("id:wifi")!.props.checked).toBe(true);
  expect(app.nativeCommands("id:wifi")).toEqual([{ name: "ack", args: { checked: true } }]);
  await app.press("Untitle");
  expect(app.nativeProps("id:wifi")!.props).toEqual({ checked: true });
});

test("native commands are read idempotently, isolated per view, and cleared explicitly", async () => {
  const app = await open("./NativeComponent.tsx");
  expect(app.nativeCommands("id:wifi")).toEqual([]);
  expect(app.nativeCommands("id:bt")).toEqual([]);
  await app.press("Pulse");
  await app.press("Seek");
  await app.press("Scan");
  const expected = [
    { name: "pulse", args: null },
    { name: "seek", args: { seconds: 3 } },
  ];
  expect(app.nativeCommands("id:wifi")).toEqual(expected);
  expect(app.nativeCommands("id:wifi")).toEqual(expected);
  expect(app.nativeCommands("id:bt")).toEqual([{ name: "scan", args: null }]);

  app.clearNativeCommands("id:wifi");
  expect(app.nativeCommands("id:wifi")).toEqual([]);
  expect(app.nativeCommands("id:bt")).toEqual([{ name: "scan", args: null }]);

  await app.press("Pulse");
  expect(app.nativeCommands("id:wifi")).toEqual([{ name: "pulse", args: null }]);
  expect(app.nativeCommands("id:missing")).toBeNull();
});

test("unmounting discards commands and ignores stale-ref calls", async () => {
  const app = await open("./NativeComponent.tsx");
  await app.press("Pulse");
  expect(app.nativeCommands("id:wifi")).toHaveLength(1);

  await app.press("ToggleMount");
  expect(app.nativeCommands("id:wifi")).toBeNull();
  // Calling command() on the stale ref while unmounted is ignored.
  await app.press("Pulse");
  expect(app.nativeCommands("id:wifi")).toBeNull();

  await app.press("ToggleMount");
  expect(app.nativeCommands("id:wifi")).toEqual([]);
});

test("buffer holds 256 commands and throws ERR_NSH_TEST_OVERFLOW on 257 until cleared", async () => {
  const app = await open("./NativeComponent.tsx");
  await app.press("Fill256");
  const full = app.nativeCommands("id:wifi")!;
  expect(full).toHaveLength(256);
  expect(full[0]).toEqual({ name: "pulse", args: { i: 0 } });
  expect(full[255]).toEqual({ name: "pulse", args: { i: 255 } });

  await app.press("Pulse");
  await expect(async () => app.nativeCommands("id:wifi")).rejects.toMatchObject({
    code: "ERR_NSH_TEST_OVERFLOW",
  });
  await expect(async () => app.nativeCommands("id:wifi")).rejects.toMatchObject({
    code: "ERR_NSH_TEST_OVERFLOW",
  });

  app.clearNativeCommands("id:wifi");
  expect(app.nativeCommands("id:wifi")).toEqual([]);
});

test("non-native, missing, and ambiguous selectors are rejected", async () => {
  const app = await open("./NativeComponent.tsx");
  expect(() => app.nativeProps("id:plain")).toThrow(/not a native component/);
  expect(() => app.nativeCommands("id:plain")).toThrow(/not a native component/);
  expect(() => app.clearNativeCommands("id:plain")).toThrow(/not a native component/);
  await expect(app.nativeEvent("id:plain", "change")).rejects.toThrow(/not a native component/);
  await expect(async () => app.clearNativeCommands("id:missing")).rejects.toMatchObject({
    code: "ERR_NSH_TEST_NOT_FOUND",
  });

  await app.press("ToggleDup");
  expect(() => app.nativeCommands("id:wifi")).toThrow(/matches 2 views/);
  expect(() => app.clearNativeCommands("id:wifi")).toThrow(/matches 2 views/);
});
