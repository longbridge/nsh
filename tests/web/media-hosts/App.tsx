// The web check of the hosts images, videos and sounds come from (`crates/nsh-platform-web/web/media-hosts-browser.test.mjs`):
// `nsh.json` lists `listed.test` and `cdn.test`. The test's server answers for them and for `other.test`, redirects
// `/to-cdn/…` and `/to-other/…` there, and hears from `loaded` what the app shows.
import { AudioPlayer, Image, mount, Video, View } from "nsh";
import asset from "./dot.png";

const dot = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGNgaGj4DwAEBQKA0fJ0xwAAAABJRU5ErkJggg==";
const bytes = Uint8Array.from(atob(dot), (c) => c.charCodeAt(0));

const images = {
  asset,
  data: `data:image/png;base64,${dot}`,
  blob: URL.createObjectURL(new Blob([bytes], { type: "image/png" })),
  direct: "http://listed.test/direct/image.png",
  redirected: "http://listed.test/to-cdn/image.png",
  refused: "http://listed.test/to-other/image.png",
};

const loaded = (what: string) => void fetch(`http://listed.test/loaded/${what}`).catch(() => {});

// Held on to: a player nothing refers to is released.
const players = ((globalThis as { players?: AudioPlayer[] }).players = [] as AudioPlayer[]);
for (const way of ["to-cdn", "to-other"]) {
  const player = new AudioPlayer(`http://listed.test/${way}/sound.mp4`);
  player.on("load", () => loaded(`sound-${way}`));
  player.preload();
  players.push(player);
}

mount(() => (
  <View style={{ flex: 1 }}>
    {Object.entries(images).map(([name, src]) => (
      <Image src={src} onLoad={() => loaded(name)} style={{ width: 20, height: 20 }} />
    ))}
    {["to-cdn", "to-other"].map((way) => (
      <Video
        src={`http://listed.test/${way}/video.mp4`}
        poster={`http://listed.test/${way}/poster.png`}
        paused
        muted
        onLoad={() => loaded(`video-${way}`)}
        style={{ width: 40, height: 40 }}
      />
    ))}
  </View>
));
