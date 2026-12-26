#!/usr/bin/env python3
"""Checks on an emulator that a form's POST keeps to the pages a web view may show, wherever a frame or a redirect aims it.

Serves both sites itself: http://127.0.0.1, which the web view may show, and http://10.0.2.2, an emulator's name for this
computer, which it may not.

`ANDROID_SERIAL` selects the emulator, `NSH` the CLI (`nsh` by default).
"""

import http.server
import os
import pathlib
import subprocess
import sys
import threading
import urllib.parse

PORT = 8788
OTHER = f"http://10.0.2.2:{PORT}"
SUBMIT = "<script>setTimeout(() => document.forms[0].submit(), 300)</script>"
# Tells the app what its frames say, and answers it.
PAGE = """<!doctype html><script>
addEventListener("message", (e) => nsh.postMessage(e.source === null || e.source === window ? "here" : e.data));
</script>"""
LANDED = """<!doctype html><script>
const line = "landed at " + location.hostname;
top === self ? nsh.postMessage(line) : parent.postMessage("frame " + line, "*");
</script>"""


def form(action, more=""):
    return f'<form method=post action="{action}" {more}><button style="width: 100%; height: 100px">Send</button></form>'


def frame(src):
    return f'<iframe src="{src}" style="position: fixed; inset: 0; width: 100%; height: 100%; border: 0"></iframe>'


DOCUMENTS = {
    "/page": PAGE + form(OTHER + "/landed") + SUBMIT,
    "/blank": PAGE + form(OTHER + "/landed", "target=_blank"),
    "/own-frame": PAGE + frame("/aims-at-top"),
    "/aims-at-top": form(OTHER + "/landed", "target=_top") + SUBMIT,
    "/other-frame": PAGE + frame(OTHER + "/pressed"),
    "/pressed": form(OTHER + "/landed", "target=_top"),
    "/in-frame": PAGE + frame(OTHER + "/in-place"),
    "/in-place": form(OTHER + "/landed") + SUBMIT,
    "/granted": PAGE + form("/landed") + SUBMIT,
    "/sent-on": PAGE + form("/redirect") + SUBMIT,
    # Submitted before its own page finished loading.
    "/sent-on-early": PAGE + form("/redirect") + "<script>document.forms[0].submit()</script>",
    "/landed": LANDED,
}


class Sites(http.server.BaseHTTPRequestHandler):
    def answer(self):
        self.rfile.read(int(self.headers.get("Content-Length") or 0))
        path = urllib.parse.urlsplit(self.path).path
        body = DOCUMENTS.get(path, "").encode()
        self.send_response(307 if path == "/redirect" else 204 if path == "/empty" else 200 if body else 404)
        if path == "/redirect":
            self.send_header("Location", OTHER + "/landed")
        self.send_header("Content-Type", "text/html")
        if path != "/empty":
            self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    do_GET = do_POST = answer

    def log_message(self, *args):
        pass


def main():
    serial = os.environ.get("ANDROID_SERIAL")
    adb = ["adb"] + (["-s", serial] if serial else [])
    server = http.server.ThreadingHTTPServer(("127.0.0.1", PORT), Sites)
    server.daemon_threads = True
    threading.Thread(target=server.serve_forever, daemon=True).start()
    subprocess.run(adb + ["reverse", f"tcp:{PORT}", f"tcp:{PORT}"], check=True, stdout=subprocess.DEVNULL)
    try:
        test = pathlib.Path(__file__).parent / "webview-posts.test.tsx"
        command = [os.environ.get("NSH", "nsh"), "test", str(test), "--target", "android"]
        command += ["--device", serial] if serial else []
        return subprocess.run(command).returncode
    finally:
        subprocess.run(adb + ["reverse", "--remove", f"tcp:{PORT}"], check=False)


if __name__ == "__main__":
    sys.exit(main())
