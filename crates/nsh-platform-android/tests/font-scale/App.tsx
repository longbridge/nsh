import { fontScale, mount, Text, View } from "nsh";
import { Input } from "nsh/base";

// What FontScaleRegression.java measures at each of the system's font sizes.
mount(() => (
  <View style={{ flex: 1, paddingTop: 60, paddingLeft: 20, gap: 8, alignItems: "flex-start" }}>
    <Text style={{ fontSize: 10 }}>10</Text>
    <Text style={{ fontSize: 14 }}>14</Text>
    <Text style={{ fontSize: 17 }}>17</Text>
    <Text style={{ fontSize: 24 }}>24</Text>
    <Text style={{ fontSize: 30 }}>30</Text>
    <Text style={{ fontSize: 48 }}>48</Text>
    <Input defaultValue="field" style={{ fontSize: 24, width: 200 }} />
    <Text allowFontScaling={false} style={{ fontSize: 12 }}>{`scale ${fontScale().toFixed(2)}`}</Text>
  </View>
));
