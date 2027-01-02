import { mount, signal, Text, View, type JSX } from "nsh";
import { ContextMenu, MenuItem, TextView } from "nsh/base";

const heard = signal("");
const hear = (what: string) => heard.update((before) => `${before} ${what}`);

/** A picture with a text, which a finger held elsewhere would select. */
function Picture(props: {
  id: string;
  inert?: boolean;
  card?: boolean;
  onPress?: () => void;
  onLongPress?: () => void;
}) {
  return (
    <View
      testID={props.id}
      onPress={props.onPress}
      onLongPress={props.onLongPress}
      delayLongPress={600}
      style={{
        width: 200,
        height: 100,
        justifyContent: "center",
        backgroundColor: "#93c5fd",
        pointerEvents: props.inert ? "box-none" : "auto",
        ...(props.card && { overflow: "hidden", borderRadius: 12, boxShadow: "0 4px 12px #00000055" }),
      }}
    >
      <Text style={{ textAlign: "center" }}>Picture</Text>
    </View>
  );
}

/** An image inside a link, which the app draws. */
function LinkedImage(props: { draw: () => JSX.Element }) {
  return (
    <TextView
      selectable
      markdown="[![A picture](picture.png)](https://example.com/page)"
      linkMenus={[{ id: "share", label: "Share link" }]}
      onLinkPress={() => hear("link")}
      onContextMenuSelect={({ id }) => hear(id)}
      onSelectionChange={({ text }) => hear(`selected ${text}`)}
      renderImage={props.draw}
    />
  );
}

/** Linked images: one without a press of its own, one with a long press, one
 * that has a shadow and clips its content, one that takes no touch itself, one
 * with a tap too and one with a menu, and what was heard, in order. */
function App() {
  return (
    <View style={{ flex: 1, paddingTop: 64, gap: 12, paddingHorizontal: 16, backgroundColor: "#ffffff" }}>
      <Text>{`Heard:${heard()}`}</Text>
      <LinkedImage draw={() => <Picture id="plain" />} />
      <LinkedImage draw={() => <Picture id="own" onLongPress={() => hear("own")} />} />
      <LinkedImage draw={() => <Picture id="card" card onLongPress={() => hear("card")} />} />
      <LinkedImage draw={() => <Picture id="inert" inert onLongPress={() => hear("inert")} />} />
      <LinkedImage
        draw={() => <Picture id="both" onPress={() => hear("tap")} onLongPress={() => hear("both")} />}
      />
      <LinkedImage
        draw={() => (
          <ContextMenu trigger={<Picture id="menu" />}>
            <MenuItem>
              <Text>Save image</Text>
            </MenuItem>
          </ContextMenu>
        )}
      />
    </View>
  );
}

mount(App);
