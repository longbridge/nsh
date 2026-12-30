import { mount, signal, View } from "nsh";

const over = { position: "absolute", top: 0, left: 0, right: 0, bottom: 0 } as const;
const on = signal(true);

/** A red card under a view with `backdropFilter`. */
const Card = (props: { id: string; filter: string }) => (
  <View testID={props.id} style={{ width: 120, height: 40, backgroundColor: "#f00" }}>
    <View style={{ ...over, backdropFilter: props.filter }} />
  </View>
);

mount(() => (
  <View testID="root" style={{ flex: 1, backgroundColor: "#fff", paddingTop: 60, paddingLeft: 20, gap: 12 }}>
    <Card id="gray" filter="grayscale(1)" />
    <Card id="invert" filter="invert(1)" />
    <Card id="dim" filter="brightness(0.5)" />
    <Card id="blurred" filter="blur(4px) grayscale(1)" />
    <Card id="switched" filter={on() ? "invert(1)" : "none"} />
    {/* A blur over a view that only filters colors: it shows them filtered. */}
    <View testID="stacked" style={{ width: 120, height: 40, backgroundColor: "#f00" }}>
      <View style={{ ...over, backdropFilter: "invert(1)" }} />
      <View style={{ ...over, backdropFilter: "blur(4px)" }} />
    </View>
    <View testID="switch" style={{ width: 120, height: 40 }} onPress={() => on.set(!on())} />
  </View>
));
