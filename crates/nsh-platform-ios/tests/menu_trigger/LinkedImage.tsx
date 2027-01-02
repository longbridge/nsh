import { mount, signal, Text, View, type JSX } from "nsh";
import { ContextMenu, MenuItem, TextView } from "nsh/base";

const heard = signal("");
const hear = (what: string) => heard.update((before) => `${before} ${what}`);

function Picture(props: { id: string; onLongPress?: () => void }) {
  return (
    <View
      testID={props.id}
      onLongPress={props.onLongPress}
      style={{ width: 200, height: 100, backgroundColor: "#93c5fd" }}
    />
  );
}

/** An image inside a link, which the app draws. */
function LinkedImage(props: { draw: () => JSX.Element }) {
  return (
    <TextView
      markdown="[![A picture](picture.png)](https://example.com/page)"
      linkMenus={[{ id: "share", label: "Share link" }]}
      onContextMenuSelect={({ id }) => hear(id)}
      renderImage={props.draw}
    />
  );
}

/** Three linked images, one with a long press of its own and one with a
 * menu, and what was heard, in order. */
function App() {
  return (
    <View style={{ flex: 1, paddingTop: 80, gap: 16, paddingHorizontal: 16, backgroundColor: "#ffffff" }}>
      <Text>{`Heard:${heard()}`}</Text>
      <LinkedImage draw={() => <Picture id="plain" />} />
      <LinkedImage draw={() => <Picture id="own" onLongPress={() => hear("own")} />} />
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
