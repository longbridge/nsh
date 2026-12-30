import { mount, View } from "nsh";

const point = (testID: string, x: number, y: number) => (
  <View testID={testID} style={{ position: "absolute", left: x - 1, top: y - 1, width: 2, height: 2 }} />
);

/** A blue box, its corners 24, with an inset red shadow. The points count from the box's corner, borders included. */
function Box(props: { id: string; borders: Record<string, number>; shadow: string; edge: [number, number]; inside?: [number, number] }) {
  return (
    <View>
      <View
        style={{ width: 140, height: 100, backgroundColor: "#00f", borderRadius: 24, borderColor: "#000", ...props.borders, boxShadow: props.shadow }}
      />
      {point(`${props.id}-edge`, ...props.edge)}
      {props.inside && point(`${props.id}-inside`, ...props.inside)}
    </View>
  );
}

mount(() => (
  <View testID="root" style={{ flex: 1, backgroundColor: "#fff", paddingTop: 60, paddingLeft: 20, gap: 12 }}>
    {/* The border's inner edge: radius 14 around (24, 24). The ring's: radius 4. */}
    <Box id="ring" borders={{ borderWidth: 10 }} shadow="inset 0 0 0 10px #f00" edge={[15.5, 15.5]} inside={[22.6, 22.6]} />
    <Box id="blurred" borders={{ borderWidth: 10 }} shadow="inset 0 0 8px 16px #f00" edge={[15.5, 15.5]} />
    {/* Borders of two widths: the inner corner is an ellipse, 20 wide and 8 high, around (24, 24). */}
    <Box id="uneven" borders={{ borderTopWidth: 16, borderLeftWidth: 4 }} shadow="inset 0 0 0 10px #f00" edge={[11, 19.5]} />
    <Box id="bare" borders={{}} shadow="inset 0 0 0 10px #f00" edge={[8.5, 8.5]} inside={[15.5, 15.5]} />
  </View>
));
