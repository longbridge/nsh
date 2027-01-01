import { readFile } from "fs/promises";
import { mount, signal, Text, View } from "nsh";
import process from "process";

// `run.py`'s server. It puts the files in the app's data directory and checks the parts.
const SERVER = "http://127.0.0.1:8936/";
const PART = 8 * 1024 * 1024;
const seen = signal("");

const post = async (path: string, body: BodyInit, signal?: AbortSignal) =>
  (await fetch(SERVER + path, { method: "POST", body, signal })).text();
const failure = async (work: () => Promise<unknown>) => {
  try {
    await work();
    return "sent";
  } catch (error) {
    return error instanceof TypeError ? "failed" : (error as Error).name;
  }
};

// Nothing holds the file's bytes once this returns.
const canceled = async (path: string) => {
  const stop = new AbortController();
  const bytes = await readFile(path);
  const sent = failure(() => post(`stall/0/${bytes.length}`, bytes, stop.signal));
  await post("stalled", "");
  stop.abort();
  return sent;
};

(async () => {
  const [path, other] = (await post("files", process.dataDir!)).split("\n");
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
  const put = async (at: number, length: number, kind = "part") => {
    const part = bytes.subarray(at, at + length);
    const answer = await post(`${kind}/${at}/${part.length}`, part);
    if (answer !== "same") wrong.push(`${kind} ${at}: ${answer}`);
  };
  const started = performance.now();
  for (let at = 0; at < bytes.length; at += PART) await put(at, PART);
  const one = performance.now();
  for (let at = 0; at < bytes.length; at += 4 * PART) {
    await Promise.all([0, 1, 2, 3].map((i) => at + i * PART).filter((at) => at < bytes.length).map((at) => put(at, PART)));
  }
  const four = performance.now();
  await put(1, bytes.length - 1);
  // A redirect that keeps the body has the system ask for its stream again.
  await put(PART, PART, "moved");
  sending = false;
  await post("times", `one at a time ${one - started} ms, four at once ${four - one} ms, longest gap ${gap} ms`);

  const cancel = await canceled(other);
  await post("canceled", "");

  // The server changes the file once a part has begun to arrive, and later parts find it changed.
  const during = await failure(() => post(`change/0/${8 * PART}`, bytes.subarray(0, 8 * PART)));
  const after = await failure(() => post(`part/0/${PART}`, bytes.subarray(0, PART)));
  return `${wrong.join(", ") || "same"} | ${cancel} | ${during} | ${after}`;
})().catch(String).then((result) => {
  seen.set(result);
  return post("result", result);
});

mount(() => (
  <View style={{ flex: 1, paddingTop: 64 }}>
    <Text>{seen()}</Text>
  </View>
));
