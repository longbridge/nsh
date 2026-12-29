import { mount, signal, Text, View } from "nsh";
import { Window } from "nsh/desktop";
import { NativeDialog } from "test/native-dialog";

function App() {
  const result = signal("idle");
  return (
    <View style={{ flex: 1 }}>
      <Text>{result()}</Text>
      <View
        onPress={async () => {
          try {
            const picked = await NativeDialog.openFolder();
            result.set(picked === null ? "cancelled" : `picked: ${picked}`);
          } catch (e) {
            result.set(`error: ${(e as Error).message}`);
          }
        }}
      >
        <Text>Pick Native Folder</Text>
      </View>
    </View>
  );
}

mount(() => <Window id="main">{App}</Window>);
