import { mount, View } from "nsh";
import { ResizablePanel, ResizablePanelGroup } from "nsh/base";

mount(() => (
  <View style={{ width: 400, height: 200 }}>
    <ResizablePanelGroup axis="horizontal" handleAccessibilityLabel="Divider">
      <ResizablePanel testID="sidebar" size={150} minSize={0} collapseBelow={60} />
      <ResizablePanel />
    </ResizablePanelGroup>
  </View>
));
