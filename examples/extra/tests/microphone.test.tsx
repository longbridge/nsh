// Raw audio with `nsh-extra`'s `Microphone`: the module's fake microphone
// (`"nsh-extra/microphone"`) records at once in headless runs, the test
// records samples into it (`app.fake(MICROPHONE, "record", [samples])`),
// and the capture's frames come in the format the app asked for.
import { beforeEach, expect, open, test } from "nsh/test";
import type { App } from "nsh/test";

const MICROPHONE = "nsh-extra/microphone";

let app: App;
const record = (samples: number[], sampleRate?: number, channels?: number) =>
  app.fake(MICROPHONE, "record", sampleRate === undefined ? [samples] : [samples, sampleRate, channels]);
const end = (error?: string) => app.fake(MICROPHONE, "end", error === undefined ? [] : [error]);

beforeEach(async () => {
  app = await open("../App.tsx");
  await app.press("label:Record");
  await app.waitFor("text:microphone: recording");
});

test("frames come in the format asked for, with their level", async () => {
  expect(await app.fake(MICROPHONE, "requests")).toEqual([
    { sampleRate: 16000, channels: 1, format: "i16", frameMs: 20 },
  ]);
  // 40 ms at the capture's own rate: two 20 ms frames of 320 samples.
  await record(Array(640).fill(0.5));
  await app.waitFor("text:frames: 2, bytes: 1280");
  expect(app.texts()).toContain("level: 0.50");
});

test("a device's rate and channels are converted", async () => {
  // 20 ms of a 48 kHz stereo device, and a little more: one 16 kHz mono frame.
  await record(Array(48 * 25 * 2).fill(0.25), 48000, 2);
  await app.waitFor("text:frames: 1, bytes: 640");
  expect(app.texts()).toContain("level: 0.25");
});

test("stopping reports what is left of the last frame, then the end", async () => {
  await record(Array(400).fill(0.1));
  await app.waitFor("text:frames: 1, bytes: 640");
  await app.press("label:Record");
  await app.waitFor("text:microphone: ended");
  expect(app.texts()).toContain("frames: 2, bytes: 800");
});

test("the microphone's failure ends the capture with its error", async () => {
  await end("audio-capture");
  await app.waitFor("text:microphone: ended audio-capture");
  // The microphone was told: nothing records any more.
  await expect(() => record([0])).rejects.toThrow("no microphone capture records");
});
