#!/usr/bin/env python3
"""Checks on a device the `statusText` of `fetch`'s responses.

`ANDROID_SERIAL` selects the device, `NSH` the CLI (`nsh` by default).
"""

import http.server
import os
import pathlib
import subprocess
import sys
import threading
import urllib.parse

PORT = 8936


class Handler(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        _, status, reason = urllib.parse.unquote(self.path).split("/")
        self.send_response(int(status), reason)
        if status == "302":
            self.send_header("Location", "/200/After%20a%20redirect")
        self.send_header("Content-Length", "0")
        self.end_headers()

    def log_message(self, *args):
        pass


def main():
    server = http.server.ThreadingHTTPServer(("127.0.0.1", PORT), Handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    serial = os.environ.get("ANDROID_SERIAL")
    adb = ["adb"] + (["-s", serial] if serial else [])
    subprocess.run(adb + ["reverse", f"tcp:{PORT}", f"tcp:{PORT}"], check=True, stdout=subprocess.DEVNULL)
    try:
        test = pathlib.Path(__file__).parent / "status.test.tsx"
        command = [os.environ.get("NSH", "nsh"), "test", str(test), "--target", "android"]
        return subprocess.run(command + (["--device", serial] if serial else [])).returncode
    finally:
        subprocess.run(adb + ["reverse", "--remove", f"tcp:{PORT}"], stdout=subprocess.DEVNULL)


if __name__ == "__main__":
    sys.exit(main())
