#!/usr/bin/env python3
"""Checks on a device or an emulator what a web view reports of a page that cannot be loaded.

Serves the pages itself: over HTTP, and over HTTPS with a certificate made here, which the device does not trust.

`ANDROID_SERIAL` selects the device, `NSH` the CLI (`nsh` by default).
"""

import http.server
import os
import pathlib
import ssl
import subprocess
import sys
import tempfile
import threading

PORT, UNTRUSTED_PORT, UNREACHABLE_PORT = 8790, 8791, 8792
UNTRUSTED = f"https://127.0.0.1:{UNTRUSTED_PORT}"
PAGE = "<!doctype html><p>A page</p>"
DOCUMENTS = {
    "/page": PAGE,
    "/resources": PAGE + f'<img src="{UNTRUSTED}/image.png"><iframe src="{UNTRUSTED}/page"></iframe>',
}
REDIRECTS = {
    "/redirect-untrusted": f"{UNTRUSTED}/page",
    "/redirect-unreachable": f"http://127.0.0.1:{UNREACHABLE_PORT}/page",
}


class Site(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        body = DOCUMENTS.get(self.path, PAGE).encode()
        to = REDIRECTS.get(self.path)
        self.send_response(302 if to else 200 if self.path in DOCUMENTS else 404)
        if to:
            self.send_header("Location", to)
        self.send_header("Content-Type", "text/html")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *args):
        pass


def serve(port, tls=None):
    server = http.server.ThreadingHTTPServer(("127.0.0.1", port), Site)
    server.daemon_threads = True
    if tls:
        server.socket = tls.wrap_socket(server.socket, server_side=True)
    threading.Thread(target=server.serve_forever, daemon=True).start()


def untrusted():
    """TLS with a certificate no one trusts."""
    tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    with tempfile.TemporaryDirectory() as folder:
        key, certificate = f"{folder}/key.pem", f"{folder}/certificate.pem"
        subprocess.run(
            ["openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "2", "-subj", "/CN=127.0.0.1",
             "-keyout", key, "-out", certificate],
            check=True, stderr=subprocess.DEVNULL)
        tls.load_cert_chain(certificate, key)
    return tls


def main():
    serial = os.environ.get("ANDROID_SERIAL")
    adb = ["adb"] + (["-s", serial] if serial else [])
    serve(PORT)
    serve(UNTRUSTED_PORT, untrusted())
    ports = [f"tcp:{PORT}", f"tcp:{UNTRUSTED_PORT}"]
    for port in ports:
        subprocess.run(adb + ["reverse", port, port], check=True, stdout=subprocess.DEVNULL)
    try:
        test = pathlib.Path(__file__).parent / "webview-load-failure.test.tsx"
        command = [os.environ.get("NSH", "nsh"), "test", str(test), "--target", "android"]
        command += ["--device", serial] if serial else []
        return subprocess.run(command).returncode
    finally:
        for port in ports:
            subprocess.run(adb + ["reverse", "--remove", port], check=False)


if __name__ == "__main__":
    sys.exit(main())
