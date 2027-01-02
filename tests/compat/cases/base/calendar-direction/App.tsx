import { mount, View } from "nsh";
import { Calendar } from "nsh/base";

mount(() => (
  <View style={{ direction: "ltr", flex: 1 }}>
    <Calendar defaultValue="2026-10-14" rowStyle={{ direction: "rtl" }} />
  </View>
));
