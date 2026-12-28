import { type Child, mount, signal, Text, View, WebView } from "nsh";

const swatch = signal("#ff0000");
const shown = signal(true);
const web = signal(false);

const boxShadow = "0 2px 6px rgba(0,0,0,0.2)";
// Content clipped to continuous corners is drawn in pieces.
const clipped = { borderRadius: 20, borderCurve: "continuous", overflow: "hidden" } as const;
const at = { position: "absolute", left: 20, top: 20, width: 300, height: 300 } as const;

/** Each card blurs the ones before it, all in one place, and holds a blurred view of its own. */
const Card = (props: { testID?: string; children?: Child }) => (
  <View testID={props.testID} style={{ ...at, ...clipped, backgroundColor: "rgba(0,0,0,0.004)", backdropFilter: "blur(4px)", boxShadow }}>
    <View style={{ width: 40, height: 40, backgroundColor: "#ffffff80", backdropFilter: "blur(4px)", boxShadow }} />
    {props.children}
  </View>
);

mount(() => (
  <View testID="root" style={{ flex: 1, backgroundColor: "#ffffff" }}>
    {() => web() ? <WebView html="<body style='margin:0;background:#0f0'></body>" style={at} /> : null}
    {Array.from({ length: 10 }, () => <Card />)}
    <Card>
      {() => shown() ? (
        <View style={{ position: "absolute", left: 50, top: 50, right: 50, bottom: 50, backgroundColor: swatch() }} />
      ) : null}
    </Card>
    {Array.from({ length: 8 }, () => <Card />)}
    <Card testID="top" />
    <View style={{ position: "absolute", top: 340, flexDirection: "row", gap: 20 }}>
      <Text testID="blue" onPress={() => swatch.set("#0000ff")}>blue</Text>
      <Text testID="show" onPress={() => shown.set(!shown())}>show</Text>
      <Text testID="web" onPress={() => web.set(true)}>web</Text>
    </View>
  </View>
));
