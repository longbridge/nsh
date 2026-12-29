import { AudioPlayer, mount, Video, type VideoRef, View } from "nsh";

// Packaged and served by run.py, which hears here how each source went.
const server = "http://127.0.0.1:8787";
const files = ["direct", "to-granted", "to-refused", "late-refused"];
const videos = [
  ...files,
  // Servers that refuse the requests NSH makes first, or do not answer them.
  "no-range",
  "refuses-two",
  "silent",
  "playlist.m3u8",
  "to-playlist.m3u8",
  "to-refused.m3u8",
  "stream?list=a.m3u8",
];

/** Plays, seeks once it is loaded and reports where that ends: once, for each source. */
function follow(name: string, seek: (time: number) => void, next?: () => void) {
  let sought = false;
  let done = false;
  const report = (what: string) => {
    if (done) return;
    done = true;
    void fetch(`${server}/report/${name}/${encodeURIComponent(what)}`).catch(() => {});
    next?.();
  };
  return {
    progress(time: number, duration: number) {
      if (name.includes("m3u8")) {
        // Into the second segment.
        if (time > 5) report("played");
      } else if (sought && time > 40) report(`sought in ${Math.round(duration)}`);
      else if (!sought && time > 0) {
        sought = true;
        seek(40);
      }
    },
    error: (message: string) => report(message),
  };
}

// One after the other: each pauses the one before, by the audio focus. Held on to, as a player nothing refers to is
// released.
const players = ((globalThis as { players?: AudioPlayer[] }).players = [] as AudioPlayer[]);
function listen([source, ...rest]: string[]) {
  if (!source) return;
  const player = new AudioPlayer(`${server}/audio/${source}`);
  players.push(player);
  const on = follow(`audio/${source}`, (time) => player.seek(time), () => {
    player.pause();
    listen(rest);
  });
  player.on("progress", (e) => on.progress(e.currentTime, e.duration));
  player.on("error", (e) => on.error(e.message));
  player.play().catch((e) => on.error(e.message));
}
listen(files);

mount(() => (
  <View style={{ flex: 1, paddingTop: 64 }}>
    {videos.map((source) => {
      let video!: VideoRef;
      const on = follow(`video/${source}`, (time) => video.seek(time));
      return (
        <Video
          ref={(v) => (video = v)}
          src={`${server}/video/${source}`}
          muted
          onProgress={(e) => on.progress(e.currentTime, e.duration)}
          onError={(e) => on.error(e.message)}
          style={{ width: 80, height: 45 }}
        />
      );
    })}
  </View>
));
