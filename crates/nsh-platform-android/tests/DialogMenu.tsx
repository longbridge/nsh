// Menus open in a dialog and in a sheet, each a window of its own (`dialog-menu.test.tsx`).
import { mount, signal, Text, View } from "nsh";
import { Dialog, Menu, MenuItem, Sheet } from "nsh/base";

function Actions(props: { name: string }) {
  return (
    <Menu trigger={<Text style={{ height: 48 }}>{`Open ${props.name} menu`}</Text>}>
      <MenuItem style={{ height: 48 }}>
        <Text>{`In ${props.name} menu`}</Text>
      </MenuItem>
    </Menu>
  );
}

function App() {
  const dialog = signal(false);
  const sheet = signal(false);
  return (
    <View style={{ flex: 1, padding: 48 }}>
      <Text style={{ height: 48 }} onPress={() => dialog.set(true)}>
        Open dialog
      </Text>
      <Text style={{ height: 48 }} onPress={() => sheet.set(true)}>
        Open sheet
      </Text>
      <Dialog open={dialog()} animation="none" onOpenChange={({ open }) => dialog.set(open)}>
        <View style={{ width: 280, height: 280, backgroundColor: "white" }}>
          <Actions name="dialog" />
        </View>
      </Dialog>
      <Sheet open={sheet()} onOpenChange={({ open }) => sheet.set(open)}>
        <View style={{ height: 400, backgroundColor: "white" }}>
          <Actions name="sheet" />
        </View>
      </Sheet>
    </View>
  );
}

mount(() => <App />);
