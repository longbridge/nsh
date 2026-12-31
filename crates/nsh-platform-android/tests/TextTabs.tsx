import { mount, Text, View } from "nsh";

export const LINES = ["a\tb", "\tx", "name\tprice\tchange", "长桥\t100.00\t+2%"];

mount(() => (
  <View style={{ flex: 1, paddingTop: 60, gap: 4, alignItems: "flex-start" }}>
    <Text testID="plain" style={{ fontSize: 14 }}>one line</Text>
    {LINES.map((line, i) => <Text testID={`own-${i}`} style={{ fontSize: 14 }}>{line}</Text>)}
    {LINES.map((line, i) => <Text testID={`wide-${i}`} style={{ fontSize: 14, width: 300 }}>{line}</Text>)}
    <Text testID="narrow" style={{ fontSize: 14, width: 60 }}>{"name\tprice\tchange"}</Text>
  </View>
));
