#!/usr/bin/env python3
"""Checks on a device that `fetch` waits for a body that is quiet for over a minute, but not for a response's head.

`ANDROID_SERIAL` selects the device, `NSH` the CLI (`nsh` by default). Takes about 70 seconds.
"""

import http.server
import os
import pathlib
import subprocess
import sys
import threading
import time

PORT = 8936
QUIET = 65


class Handler(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        if self.path == "/silent":
            # The client gives up and closes the connection.
            self.rfile.read(1)
            return
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        self.wfile.write(b"before ")
        time.sleep(QUIET)
        self.wfile.write(b"after")

    def log_message(self, *args):
        pass


def main():
    server = http.server.ThreadingHTTPServer(("127.0.0.1", PORT), Handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    serial = os.environ.get("ANDROID_SERIAL")
    adb = ["adb"] + (["-s", serial] if serial else [])
    subprocess.run(adb + ["reverse", f"tcp:{PORT}", f"tcp:{PORT}"], check=True, stdout=subprocess.DEVNULL)
    try:
        test = pathlib.Path(__file__).parent / "quiet.test.tsx"
        command = [os.environ.get("NSH", "nsh"), "test", str(test), "--target", "android"]
        return subprocess.run(command + (["--device", serial] if serial else [])).returncode
    finally:
        subprocess.run(adb + ["reverse", "--remove", f"tcp:{PORT}"], stdout=subprocess.DEVNULL)


if __name__ == "__main__":
    sys.exit(main())
