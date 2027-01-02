import { mount, platform, signal, Text, View } from "nsh";
import { DockArea } from "nsh/base";

mount(() => {
  const width = signal(160);
  return (
    <View testID={`host-${platform.os}`} class="flex-1 bg-white text-black p-4 gap-2">
      <DockArea
        compact={false}
        style={{ width: 560, height: 220 }}
        defaultLayout={{
          left: { layout: { type: "tabs", panels: ["Files"] }, size: 160 },
          center: { type: "tabs", panels: ["Editor"] },
        }}
        handleAccessibilityLabel="Resize files"
        handleClass="bg-gray-400 group-focus-visible:bg-blue-600"
        tabBarClass="flex-row h-8 bg-gray-100"
        tabClass="px-3 justify-center"
        renderTab={tab => <Text>{tab.panel}</Text>}
        renderPanel={panel => <View testID={panel.id} class="flex-1 p-3"><Text>{panel.id === "Files" ? "Notes.txt" : "Meeting notes"}</Text></View>}
        onLayoutChange={({ layout }) => width.set(layout.left!.size!)}
      />
      <Text>{`Files width: ${width()}`}</Text>
    </View>
  );
});
