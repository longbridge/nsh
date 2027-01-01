import { signal, Text, View } from "nsh";
import { createNavStack, NavPage, NavStack } from "nsh/base";
import { BackHandler } from "nsh/mobile";

type Route = { name: "home" } | { name: "detail" };

// What the back listeners heard, in order.
export const log = signal<string[]>([]);

// The second window shows while this is true.
export const secondOpen = signal(false);

export function stack() {
  return createNavStack<Route>([{ name: "home" }]);
}

type Nav = ReturnType<typeof stack>;

export function Pages(props: { name: string; nav: Nav }) {
  const { name, nav } = props;
  const button = (id: string, label: string, onPress: () => void) => (
    <View testID={id} style={{ width: 160, height: 24 }} onPress={onPress}>
      <Text>{label}</Text>
    </View>
  );
  return (
    <View style={{ flex: 1 }}>
      <Text>{`Log: ${log().join(",")}`}</Text>
      <NavStack state={nav} style={{ flex: 1 }}>
        {(route) => (
          <NavPage title={route.name}>
            <View style={{ flex: 1, padding: 4 }}>
              <Text>{`${name} ${route.name}`}</Text>
              {button(`${name}-push`, `Push ${name}`, () => nav.push({ name: "detail" }))}
              {/* A back listener that notes the press and passes it on. */}
              {button(`${name}-arm-false`, "Arm false", () =>
                BackHandler.on("press", () => {
                  log.update((l) => [...l, `${name}:false`]);
                  return false;
                }),
              )}
              {button(`${name}-open-second`, "Open second", () => secondOpen.set(true))}
              {button(`${name}-focus`, `Focus ${name}`, () => {})}
            </View>
          </NavPage>
        )}
      </NavStack>
    </View>
  );
}
