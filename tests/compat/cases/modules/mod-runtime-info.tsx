import { runtimeInfo, Text, View } from "nsh";

// Read when the module runs, before the entry's code.
const early = runtimeInfo();

function App() {
  const info = runtimeInfo();
  return (
    <View style={{ flex: 1, paddingTop: 64 }}>
      <Text>{`Version: ${/^\d+\.\d+\.\d+/.test(info.version)}`}</Text>
      <Text>{`Engine: ${typeof info.engine} ${info.engineVersion === null || info.engineVersion.length > 0}`}</Text>
      <Text>{`Early: ${early.version === info.version && early.engine === info.engine}`}</Text>
    </View>
  );
}

export default App;
