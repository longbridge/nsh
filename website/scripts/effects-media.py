#!/usr/bin/env python3
"""Records the Effects wall's tiles from the running demos.

For every effect of `src/lib/effects.ts` whose demo is built, plays the demo in
Chrome, uses it as `SCENES` says and writes, to `public/effects/`:

    <id>.mp4    a short silent loop
    <id>.webp   its first frame, the tile's still
    <id>-stage.webp   for a `phone` effect: its whole screen, which its page
                      shows until the demo runs

Both are encoded as well as `MEDIA_BUDGET` there allows.

Run it after changing a demo, with the player built (`bun run play`):

    python3 scripts/effects-media.py [id ...] [--public DIR] [--out DIR]

`--public` is the folder that holds `play/` (default `public`). Needs Google
Chrome, ffmpeg (libx264), and Python's `playwright` and `Pillow`.
"""

import argparse
import base64
import functools
import http.server
import io
import json
import math
import pathlib
import subprocess
import sys
import tempfile
import threading
import time

from PIL import Image
from playwright.sync_api import sync_playwright

WEBSITE = pathlib.Path(__file__).resolve().parent.parent
# The app's width in points, a phone's, and the files' width in pixels: twice
# a tile's on the wall.
POINTS = 390
# The height of the phone frame on an effect's page.
PHONE_HEIGHT = 844
PIXELS = 640
FPS = 30


class Hand:
    """The pointer, moved in real time."""

    def __init__(self, page, width, height):
        self.page, self.width, self.height = page, width, height
        self.at = (width / 2, height / 2)

    def wait(self, seconds):
        self.page.wait_for_timeout(seconds * 1000)

    def path(self, seconds, point):
        """Follows `point(t)`, `t` from 0 to 1, in fractions of the stage."""
        start = time.monotonic()
        while (t := (time.monotonic() - start) / seconds) < 1:
            self.move(*point(t))
            self.page.wait_for_timeout(8)
        self.move(*point(1))

    def move(self, x, y):
        self.at = (x * self.width, y * self.height)
        self.page.mouse.move(*self.at)

    def glide(self, x, y, seconds=0.4):
        x0, y0 = self.at[0] / self.width, self.at[1] / self.height
        ease = lambda t: t * t * (3 - 2 * t)
        self.path(seconds, lambda t: (x0 + (x - x0) * ease(t), y0 + (y - y0) * ease(t)))

    def drag(self, x, y, seconds=0.6):
        self.page.mouse.down()
        self.glide(x, y, seconds)
        self.page.mouse.up()

    def cross(self, target):
        """Drags a switch over to its other side."""
        box = target.bounding_box()
        inset = box["height"] / 2
        y = (box["y"] + inset) / self.height
        ends = [(box["x"] + inset) / self.width, (box["x"] + box["width"] - inset) / self.width]
        if target.get_attribute("aria-checked") == "true":
            ends.reverse()
        self.move(ends[0], y)
        self.drag(ends[1], y, 0.7)

    def press(self, test_id):
        self.page.get_by_test_id(test_id).click()


def sway(hand):
    """Any effect that follows the pointer: once around the middle."""
    hand.path(4, lambda t: (0.5 + 0.32 * math.sin(t * math.tau), 0.5 - 0.2 * math.sin(2 * t * math.tau)))


def tabs(hand):
    for tab in (2, 1, 3, 0):
        hand.press(f"tab-{tab}")
        hand.wait(0.95)


def switch(hand):
    knob = hand.page.get_by_role("switch").first
    hand.cross(knob)
    hand.wait(0.9)
    hand.cross(knob)
    hand.wait(0.9)


# What to do with each effect while it is recorded. A scene ends as it began,
# so the loop has no seam.
SCENES = {
    "liquid-glass-tabs": tabs,
    "holographic-card": sway,
    "gooey-switch": switch,
}

# Points of an effect's own controls under its stage, left out of the picture.
CONTROLS = {
    "holographic-card": 188,
}


def effects():
    """The effects, and the most bytes each kind of file may take."""
    code = (
        "import { EFFECTS, MEDIA_BUDGET, TILE_WIDTH } from './src/lib/effects.ts';"
        "console.log(JSON.stringify([EFFECTS.map((e) => ({ ...e, ratio: e.height / TILE_WIDTH })), MEDIA_BUDGET]))"
    )
    return json.loads(subprocess.check_output(["bun", "-e", code], cwd=WEBSITE))


def serve(directory):
    class Quiet(http.server.SimpleHTTPRequestHandler):
        def log_message(self, *args):
            pass

    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), functools.partial(Quiet, directory=str(directory)))
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return f"http://127.0.0.1:{server.server_port}"


def within(budget, path, qualities, encode):
    """Writes `path` with the first of `qualities`, best first, that fits."""
    for quality in qualities:
        encode(quality)
        if path.stat().st_size <= budget[path.suffix]:
            return quality
    size = path.stat().st_size
    path.unlink()
    raise RuntimeError(f"{path.name}: {size} bytes at the lowest quality, at most {budget[path.suffix]}: make its scene shorter or calmer")


def open_demo(browser, origin, effect, height):
    page = browser.new_page(viewport={"width": POINTS, "height": height}, device_scale_factor=2)
    errors = []
    page.on("pageerror", lambda error: errors.append(str(error)))
    page.goto(f"{origin}/play/index.html?theme=dark&idiom=phone#{effect['demo']}")
    page.wait_for_function("document.getElementById('status').style.display === 'none' && document.querySelector('#app .nsh-v')")
    page.wait_for_timeout(1500)
    return page, errors


def picture_stage(browser, origin, effect, out, budget):
    page, errors = open_demo(browser, origin, effect, PHONE_HEIGHT)
    screen = Image.open(io.BytesIO(page.screenshot())).convert("RGB")
    page.close()
    if errors:
        raise RuntimeError(f"{effect['id']}: {errors[0]}")
    path = out / f"{effect['id']}-stage.webp"
    quality = within(budget, path, range(82, 29, -4), lambda quality: screen.save(path, quality=quality, method=6))
    print(f"{effect['id']}: stage {path.stat().st_size / 1000:.0f} kB (quality {quality})")


def record(browser, origin, effect, out, budget):
    visible = POINTS * effect["ratio"]
    height = round(visible + CONTROLS.get(effect["id"], 0))
    page, errors = open_demo(browser, origin, effect, height)
    hand = Hand(page, POINTS, height)
    frames = []
    cdp = page.context.new_cdp_session(page)

    def frame(event):
        frames.append((event["metadata"]["timestamp"], event["data"]))
        cdp.send("Page.screencastFrameAck", {"sessionId": event["sessionId"]})

    with tempfile.TemporaryDirectory() as folder:
        folder = pathlib.Path(folder)
        # The still view first: Chrome sends a frame only when something changes.
        page.screenshot(path=folder / "first.jpg", type="jpeg", quality=95)
        cdp.on("Page.screencastFrame", frame)
        start = time.time()
        cdp.send("Page.startScreencast", {"format": "jpeg", "quality": 95, "maxWidth": POINTS * 2, "maxHeight": height * 2})
        SCENES.get(effect["id"], sway)(hand)
        end = time.time()
        cdp.send("Page.stopScreencast")
        page.close()
        if errors:
            raise RuntimeError(f"{effect['id']}: {errors[0]}")

        # Chrome's frames come at uneven times: each is shown until the next.
        size = f"{PIXELS}:{round(PIXELS * effect['ratio'] / 2) * 2}"
        lines = ["file 'first.jpg'", f"duration {max(0.001, frames[0][0] - start) if frames else end - start:.4f}"]
        for i, (at, data) in enumerate(frames):
            (folder / f"{i}.jpg").write_bytes(base64.b64decode(data))
            until = frames[i + 1][0] if i + 1 < len(frames) else end
            lines += [f"file '{i}.jpg'", f"duration {max(0.001, until - at):.4f}"]
        (folder / "frames.txt").write_text("\n".join(lines))
        video = out / f"{effect['id']}.mp4"
        crf = within(budget, video, range(27, 37), lambda crf: subprocess.run(
            ["ffmpeg", "-y", "-loglevel", "error", "-f", "concat", "-i", folder / "frames.txt",
             "-vf", f"fps={FPS},crop=iw:ih*{visible / height:.5f}:0:0,scale={size}:flags=lanczos:out_color_matrix=bt709:out_range=tv,format=yuv420p", "-an",
             "-c:v", "libx264", "-preset", "veryslow", "-crf", str(crf),
             # Named as sRGB: a loop without it plays lighter than its still.
             "-bsf:v", "h264_metadata=colour_primaries=1:transfer_characteristics=13:matrix_coefficients=1",
             "-movflags", "+faststart", video],
            check=True,
        ))
        # The still is the loop's own first frame, so starting the loop changes nothing.
        subprocess.run(["ffmpeg", "-y", "-loglevel", "error", "-i", video, "-frames:v", "1", folder / "still.png"], check=True)
        still = out / f"{effect['id']}.webp"
        first = Image.open(folder / "still.png").convert("RGB")
        quality = within(budget, still, range(82, 49, -4), lambda quality: first.save(still, quality=quality, method=6))
    print(f"{effect['id']}: {end - start:.1f} s, {len(frames)} frames, loop {video.stat().st_size / 1000:.0f} kB (crf {crf}), still {still.stat().st_size / 1000:.0f} kB (quality {quality})")


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("ids", nargs="*", help="effects to record (default: all that are built)")
    parser.add_argument("--public", type=pathlib.Path, default=WEBSITE / "public")
    parser.add_argument("--out", type=pathlib.Path)
    args = parser.parse_args()
    out = args.out or args.public / "effects"
    known, budget = effects()
    if unknown := set(args.ids) - {effect["id"] for effect in known}:
        sys.exit(f"unknown effects: {', '.join(sorted(unknown))}")
    chosen = [effect for effect in known if not args.ids or effect["id"] in args.ids]
    built = [effect for effect in chosen if (args.public / "play/demos" / f"{effect['demo']}.js").exists()]
    for effect in chosen:
        if effect not in built:
            print(f"{effect['id']}: its demo is not built, skipped")
    out.mkdir(parents=True, exist_ok=True)
    origin = serve(args.public)
    with sync_playwright() as playwright:
        browser = playwright.chromium.launch(channel="chrome", args=["--use-angle=metal"] if sys.platform == "darwin" else [])
        for effect in built:
            record(browser, origin, effect, out, budget)
            if effect["stage"] == "phone":
                picture_stage(browser, origin, effect, out, budget)
        browser.close()


if __name__ == "__main__":
    main()
