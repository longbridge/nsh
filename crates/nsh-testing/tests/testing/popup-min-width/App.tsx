// An app's own Select over nsh/base's, given its popup's minimum width in each
// of the ways a screen can.
import { host, mount, signal, Text, View } from "nsh";
import { Button, Select, type SelectProps } from "nsh/base";
import { Window } from "nsh/desktop";

const kind = host.params?.kind;
const items = [
  { value: "a", title: "A" },
  { value: "b", title: "B" },
];
const width = signal(160);
const on = signal(false);

const Field = (props: Pick<SelectProps, "popupClass" | "popupStyle">) => (
  <Select
    items={items}
    cover={false}
    open
    popupClass={`rounded ${props.popupClass ?? ""}`}
    popupStyle={props.popupStyle}
    accessibilityLabel="Field"
    trigger={<View style={{ width: width(), height: 24 }} />}
  />
);

function Fields() {
  switch (kind) {
    case "a class":
      return <Field popupClass="min-w-0" />;
    case "a style":
      return <Field popupStyle={{ minWidth: 0 }} />;
    case "a list of styles":
      return <Field popupStyle={[{ opacity: 1 }, { minWidth: 32 }]} />;
    case "a class that changes":
      return <Field popupClass={on() ? "min-w-8" : ""} />;
    case "a style that changes":
      return <Field popupStyle={on() ? { minWidth: 0 } : { opacity: 1 }} />;
    default:
      return <Field />;
  }
}

mount(() => (
  <Window id="main">
    <View style={{ width: 800, height: 600 }}>
      <Fields />
      <Text>{`Trigger ${width()}, ${on() ? "on" : "off"}`}</Text>
      <View style={{ position: "absolute", top: 500, left: 0 }}>
        <Button testID="wider" style={{ width: 40, height: 20 }} onPress={() => width.set(width() + 80)} />
        <Button testID="narrower" style={{ width: 40, height: 20 }} onPress={() => width.set(width() - 80)} />
        <Button testID="change" style={{ width: 40, height: 20 }} onPress={() => on.set(!on())} />
      </View>
    </View>
  </Window>
));
