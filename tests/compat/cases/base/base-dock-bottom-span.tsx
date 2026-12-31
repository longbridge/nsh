// `DockArea`'s `bottomDockSpan`: which regions the bottom dock sits
// beneath. The panels keep what they show as it changes, a zoomed one too.
import { signal, Text, View } from "nsh";
import { type BottomDockSpan, DockArea, type DockAreaRef } from "nsh/base";

const spans: BottomDockSpan[] = ["center", "leftAndCenter", "centerAndRight", "full"];

export default function BaseDockBottomSpan() {
  const span = signal<BottomDockSpan>("center");
  let area: DockAreaRef | undefined;
  const zoom = async () => area?.toggleZoom(await area.groupOf("main"));
  const dock = (panel: string) => ({ layout: { type: "tabs" as const, panels: [panel] }, size: 100 });
  return (
    <View style={{ paddingTop: 20 }}>
      <View style={{ width: 390, height: 300 }}>
        <DockArea
          ref={r => (area = r)}
          compact={false}
          bottomDockSpan={span()}
          defaultLayout={{
            center: { type: "tabs", panels: ["main"] },
            left: dock("files"),
            right: dock("outline"),
            bottom: dock("terminal"),
          }}
          class="flex-1"
          tabBarClass="flex-row h-[24px]"
          renderPanel={panel => (
            <View testID={`span-${panel.id}`} style={{ flex: 1 }}>
              <Text>{`Panel ${panel.id}`}</Text>
            </View>
          )}
        />
      </View>
      {spans.map(to => (
        <View testID={`span-to-${to}`} style={{ width: 20, height: 20 }} onPress={() => span.set(to)} />
      ))}
      <View testID="span-zoom" style={{ width: 20, height: 20 }} onPress={zoom} />
    </View>
  );
}
