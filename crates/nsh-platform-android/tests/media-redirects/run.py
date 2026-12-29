#!/usr/bin/env python3
"""Checks on a device that videos and sounds are redirected only where `capabilities.network` reaches.

Packages the app and serves it a silent MP3 under two names of the same server, of which `nsh.json` grants `127.0.0.1`
and `/granted` of `localhost`. Fails when `localhost` is asked for anything else, or a source does not go as expected.

`ANDROID_SERIAL` selects the device, `NSH` the CLI (`nsh` by default), `APK` an app packaged before.
"""

import collections
import http.server
import os
import pathlib
import re
import subprocess
import sys
import tempfile
import threading
import time
import urllib.parse

HERE = pathlib.Path(__file__).resolve().parent
APP = "com.longbridge.nsh.android.mediaredirects.tests"
# The port App.tsx asks, on the device.
PORT = 8787
# A frame of silence: MPEG 1 layer III, 128 kbit/s, 44.1 kHz, 26 ms.
FRAME = b"\xff\xfb\x90\x00" + bytes(413)
SOUND = FRAME * 2297  # A minute.
# Four seconds of silence, ADTS AAC (the packed audio the platform's HLS plays): 44.1 kHz stereo, 1024 samples a frame.
SEGMENT = (bytes.fromhex("fff15080021ffc") + bytes.fromhex("210049900219002380")) * 172
SEGMENTS = 3
REFUSED = r"redirect to http://localhost:8787/refused is not granted"
PLAYLIST = "\n".join(
    ["#EXTM3U", "#EXT-X-VERSION:3", "#EXT-X-TARGETDURATION:4"]
    + [line for i in range(SEGMENTS) for line in ("#EXTINF:3.994,", f"segment-{i}.aac")]
    + ["#EXT-X-ENDLIST", ""]
).encode()


def timestamp(at):
    """The ID3 tag that says when a segment starts (90 kHz)."""
    data = b"com.apple.streaming.transportStreamTimestamp\0" + at.to_bytes(8, "big")
    frame = b"PRIV" + len(data).to_bytes(4, "big") + bytes(2) + data
    return b"ID3\4\0\0" + bytes([0, 0, 0, len(frame)]) + frame


# What App.tsx reports of each source.
EXPECTED = {
    "video/no-range": "sought in 60",
    "video/refuses-two": "sought in 60",
    "video/silent": "sought in 60",
    # The second segment is redirected to a granted host.
    "video/playlist.m3u8": "played",
    "video/to-playlist.m3u8": "played",
    "video/to-refused.m3u8": REFUSED,
    "video/stream?list=a.m3u8": "played",
}
for kind in ("audio", "video"):
    EXPECTED[f"{kind}/direct"] = EXPECTED[f"{kind}/to-granted"] = "sought in 60"
    EXPECTED[f"{kind}/to-refused"] = REFUSED
    # Redirected only once the player asks: it does not follow.
    EXPECTED[f"{kind}/late-refused"] = r"media error .*"

reports = {}
refused = []
asked = collections.Counter()


class Media(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def redirect(self, location):
        self.send_response(302)
        self.send_header("Location", location)
        self.send_header("Content-Length", "0")
        self.end_headers()

    def body(self, data, kind="audio/mpeg"):
        start, end = 0, len(data) - 1
        ranged = re.fullmatch(r"bytes=(\d+)-(\d*)", self.headers.get("Range", ""))
        if ranged:
            start = int(ranged[1])
            end = min(end, int(ranged[2])) if ranged[2] else end
        self.send_response(206 if ranged else 200)
        self.send_header("Content-Type", kind)
        self.send_header("Accept-Ranges", "bytes")
        self.send_header("Content-Length", str(end - start + 1))
        if ranged:
            self.send_header("Content-Range", f"bytes {start}-{end}/{len(data)}")
        self.end_headers()
        try:
            self.wfile.write(data[start : end + 1])
        except OSError:
            pass  # The player is gone.

    def do_GET(self):
        host = self.headers["Host"].split(":")[0]
        name = self.path.rsplit("/", 1)[-1]
        if self.path.startswith("/report/"):
            _, _, kind, source, what = self.path.split("/", 4)
            reports[f"{kind}/{source}"] = urllib.parse.unquote(what)
            self.body(b"", "text/plain")
            return
        if host == "localhost" and not self.path.startswith("/granted"):
            refused.append(self.path)
        asked[self.path] += 1
        first = asked[self.path] == 1
        if name in ("to-granted", "to-playlist.m3u8", "segment-1.aac") and host != "localhost":
            to = {"to-granted": "sound.mp3", "to-playlist.m3u8": "playlist"}.get(name, name)
            self.redirect(f"http://localhost:{PORT}/granted/{to}")
        elif name in ("to-refused", "to-refused.m3u8"):
            self.redirect(f"http://localhost:{PORT}/refused")
        elif name == "late-refused" and not first:
            # Redirected from the second request on.
            self.redirect(f"http://localhost:{PORT}/refused-late")
        elif (name == "no-range" and self.headers.get("Range") == "bytes=0-0") or (
            name == "refuses-two" and asked[self.path] <= 2
        ):
            self.send_response(405)
            self.send_header("Content-Length", "0")
            self.end_headers()
        elif name == "silent" and first:
            time.sleep(30)
            self.close_connection = True
        elif name in ("playlist", "playlist.m3u8", "stream?list=a.m3u8"):
            self.body(PLAYLIST, "application/x-mpegurl")
        elif name.startswith("segment-"):
            at = int(name.removeprefix("segment-").removesuffix(".aac")) * 172 * 1024 * 90000 // 44100
            self.body(timestamp(at) + SEGMENT, "audio/aac")
        else:
            self.body(SOUND)

    def log_message(self, *args):
        if os.environ.get("VERBOSE"):
            print(self.headers.get("Host"), self.requestline, file=sys.stderr)


def main():
    serial = os.environ.get("ANDROID_SERIAL")
    adb = ["adb"] + (["-s", serial] if serial else [])
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Media)
    server.daemon_threads = True
    threading.Thread(target=server.serve_forever, daemon=True).start()
    with tempfile.TemporaryDirectory() as out:
        # Packaged: the development host allows plain HTTP to `127.0.0.1` alone.
        apk = os.environ.get("APK")
        if not apk:
            nsh = os.environ.get("NSH", "nsh")
            subprocess.run([nsh, "package", str(HERE), "--target", "android", "-o", out], check=True)
            apk = next(pathlib.Path(out).rglob("*.apk"))
        subprocess.run(adb + ["install", "-r", str(apk)], check=True, stdout=subprocess.DEVNULL)
    subprocess.run(adb + ["reverse", f"tcp:{PORT}", f"tcp:{server.server_port}"], check=True, stdout=subprocess.DEVNULL)
    try:
        launch = ["shell", "am", "start", "-W", "-n", f"{APP}/com.longbridge.nsh.AppActivity"]
        subprocess.run(adb + launch, check=True, stdout=subprocess.DEVNULL)
        end = time.monotonic() + 90
        while time.monotonic() < end and reports.keys() != EXPECTED.keys():
            time.sleep(0.2)
    finally:
        subprocess.run(adb + ["reverse", "--remove", f"tcp:{PORT}"], check=False)
        subprocess.run(adb + ["uninstall", APP], check=False, stdout=subprocess.DEVNULL)
    failed = False
    for source, expected in sorted(EXPECTED.items()):
        got = reports.get(source, "nothing")
        ok = re.fullmatch(expected, got)
        failed |= not ok
        print(f"{'ok' if ok else 'FAILED'}: {source}: {got}")
    if refused:
        failed = True
        print(f"FAILED: asked of a host the app is not granted: {sorted(set(refused))}")
    return int(failed)


if __name__ == "__main__":
    sys.exit(main())
