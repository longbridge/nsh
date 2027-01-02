import { mount, View } from "nsh";
import { ResizablePanel, ResizablePanelGroup } from "nsh/base";

mount(() => (
  <View style={{ width: 400, height: 200 }}>
    <ResizablePanelGroup axis="vertical" handleInset={32} handleAccessibilityLabel="Divider">
      <ResizablePanel />
      <ResizablePanel />
    </ResizablePanelGroup>
  </View>
));
