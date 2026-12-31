import { runtimeInfo, Text, View } from "nsh";

// Read when the module runs, before the entry's code.
const early = runtimeInfo();
// Out of the template below: the suite takes a `/` right after `${` for a division, and the code
// after it for a part of a regular expression.
const semver = /^\d+\.\d+\.\d+/;

function App() {
  const info = runtimeInfo();
  return (
    <View style={{ flex: 1, paddingTop: 64 }}>
      <Text>{`Version: ${semver.test(info.version)}`}</Text>
      <Text>{`Engine: ${typeof info.engine} ${info.engineVersion === null || info.engineVersion.length > 0}`}</Text>
      <Text>{`Early: ${early.version === info.version && early.engine === info.engine}`}</Text>
    </View>
  );
}

export default App;
