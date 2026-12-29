import { mount, Notifications, signal, Text, View } from "nsh";

const shown = signal("");
const pressed = signal("");

Notifications.on("press", ({ id }) => pressed.set(`pressed ${id}`));

(async () => {
  await Notifications.requestPermission();
  // Ids that differ, with one `String.hashCode`.
  const first = await Notifications.show({ id: "row-1O", title: "The first row" });
  const second = await Notifications.show({ id: "row-20", title: "The second row" });
  // One left: the system may fold two into a group, which a press opens as a whole.
  Notifications.close("row-20");
  shown.set(first && second ? "both shown" : "not shown");
})();

mount(() => (
  <View style={{ flex: 1, paddingTop: 64 }}>
    <Text>{shown()}</Text>
    <Text>{pressed()}</Text>
  </View>
));
