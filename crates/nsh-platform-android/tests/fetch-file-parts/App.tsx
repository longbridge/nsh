import { readFile } from "fs/promises";
import { mount, signal, Text, View } from "nsh";
import process from "process";

// `run.py`'s server, through `adb reverse`. It puts the file in the app's data directory and checks the parts.
const SERVER = "http://127.0.0.1:8935/";
const PART = 8 * 1024 * 1024;
const seen = signal("");

const post = async (path: string, body: BodyInit) => (await fetch(SERVER + path, { method: "POST", body })).text();
const failure = async (work: () => Promise<unknown>) => {
  try {
    await work();
    return "sent";
  } catch (error) {
    return error instanceof TypeError ? "failed" : String(error);
  }
};

(async () => {
  const path = await post("file", process.dataDir!);
  const bytes = await readFile(path);

  // The longest time between two timers of the app while it sends.
  let gap = 0, last = performance.now(), sending = true;
  const tick = () => {
    const now = performance.now();
    gap = Math.max(gap, now - last);
    last = now;
    if (sending) setTimeout(tick, 0);
  };
  tick();
  const wrong: string[] = [];
  const put = async (at: number, length: number) => {
    const answer = await post(`part/${at}`, bytes.subarray(at, at + length));
    if (answer !== "same") wrong.push(`${at}: ${answer}`);
  };
  const started = performance.now();
  for (let at = 0; at < bytes.length; at += PART) await put(at, PART);
  const one = performance.now();
  for (let at = 0; at < bytes.length; at += 4 * PART) {
    await Promise.all([0, 1, 2, 3].map((i) => at + i * PART).filter((at) => at < bytes.length).map((at) => put(at, PART)));
  }
  const four = performance.now();
  await put(1, bytes.length - 1);
  sending = false;
  await post("times", `one at a time ${one - started} ms, four at once ${four - one} ms, longest gap ${gap} ms`);

  // The server changes the file once a part has begun to arrive, and later parts find it changed.
  const during = await failure(() => post("change/0", bytes.subarray(0, 8 * PART)));
  const after = await failure(() => post("part/0", bytes.subarray(0, PART)));
  return `${wrong.join(", ") || "same"} | ${during} | ${after}`;
})().catch(String).then((result) => {
  seen.set(result);
  return post("result", result);
});

mount(() => (
  <View style={{ flex: 1, paddingTop: 64 }}>
    <Text>{seen()}</Text>
  </View>
));
