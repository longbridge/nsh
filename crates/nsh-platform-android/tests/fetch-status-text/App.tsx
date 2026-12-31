import { mount, signal, Text, View } from "nsh";

// `run.py`'s server, through `adb reverse`: answers with the status line the path spells.
const SERVER = "http://127.0.0.1:8936/";
const seen = signal("");

const line = async (path: string) => {
  const response = await fetch(SERVER + path);
  return `${response.status} [${response.statusText}]`;
};

(async () => {
  const lines: string[] = [];
  for (const path of ["200/OK", "404/Not%20Found", "422/Card%20declined", "302/Found", "500/"]) {
    lines.push(await line(path));
  }
  seen.set(lines.join(" | "));
})();

mount(() => (
  <View style={{ flex: 1, paddingTop: 64 }}>
    <Text>{seen()}</Text>
  </View>
));
