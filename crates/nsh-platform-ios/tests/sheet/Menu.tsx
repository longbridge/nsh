import { mount, signal, Text, View } from "nsh";
import { Dialog, Menu, MenuItem } from "nsh/base";

function App() {
  const open = signal(false);
  return (
    <View style={{ flex: 1, paddingTop: 80, backgroundColor: "#ffffff" }}>
      <Text style={{ height: 48 }} onPress={() => open.set(true)}>Open sheet</Text>
      <Dialog open={open()} presentation="pageSheet" onOpenChange={({ open: next }) => open.set(next)}>
        <View style={{ flex: 1, padding: 48, backgroundColor: "#ffffff" }}>
          <Menu trigger={<Text style={{ height: 48 }}>Open menu</Text>}>
            <MenuItem style={{ height: 48 }}><Text>In menu</Text></MenuItem>
          </Menu>
        </View>
      </Dialog>
    </View>
  );
}

mount(() => <App />);
