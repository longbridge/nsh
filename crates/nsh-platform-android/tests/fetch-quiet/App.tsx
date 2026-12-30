import { mount, signal, Text, View } from "nsh";

// `run.py`'s server, through `adb reverse`.
const SERVER = "http://127.0.0.1:8936";

/** What the body of `path` is, or that it failed and after how long. */
function outcome(path: string) {
  const seen = signal(`${path} waits`);
  const start = performance.now();
  fetch(SERVER + path)
    .then((response) => response.text())
    .then((body) => seen.set(`${path} ${body}`))
    .catch(() => {
      const seconds = (performance.now() - start) / 1000;
      seen.set(`${path} failed ${seconds > 55 && seconds < 65 ? "after a minute" : `after ${seconds} s`}`);
    });
  return seen;
}

const outcomes = ["/quiet", "/silent"].map(outcome);

mount(() => (
  <View style={{ flex: 1, paddingTop: 64 }}>
    {outcomes.map((seen) => (
      <Text>{seen()}</Text>
    ))}
  </View>
));
