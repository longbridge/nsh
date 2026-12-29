import { host, LayoutAnimation, mount, signal, Text, View, type TextStyle } from "nsh";

const slow = { type: "linear", duration: 12000 } as const;

/** Texts whose boxes a slow layout animation makes larger or smaller. Their
 * words fit the box at both ends, so on the way they are as wide as at rest.
 * The bar (black) shows where the boxes are. `large` says how they begin. */
function App() {
  const large = signal(host.params.large === true);
  const box = () => ({ position: "absolute", left: 20, width: large() ? 340 : 100 }) as const;
  const toggle = () => {
    LayoutAnimation.configureNext({ duration: 12000, update: slow });
    large.update((l) => !l);
  };
  const Line = (props: { top: number; color: string; align?: TextStyle["textAlign"]; words?: string }) => (
    <Text
      style={{
        ...box(),
        top: props.top,
        height: large() ? 45 : 30,
        color: props.color,
        fontSize: 20,
        fontWeight: "700",
        textAlign: props.align,
      }}
    >
      {props.words ?? "HHHH"}
    </Text>
  );
  return (
    <View testID="root" style={{ flex: 1, backgroundColor: "#ffffff" }}>
      <View testID="toggle" onPress={toggle} style={{ position: "absolute", left: 20, top: 60, width: 100, height: 40 }}>
        <Text>Toggle</Text>
      </View>
      <View style={{ ...box(), top: 110, height: 4, backgroundColor: "#000000" }} />
      <Line top={130} color="#ff00ff" />
      <Line top={180} color="#00ffff" align="center" />
      <Line top={230} color="#0000ff" align="right" />
      <Line top={280} color="#ff0000" words="שששש" />
    </View>
  );
}

mount(() => <App />);
