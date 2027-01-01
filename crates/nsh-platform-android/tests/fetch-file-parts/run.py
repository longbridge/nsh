#!/usr/bin/env python3
"""Sends parts of a large file from a device and checks what arrives.

With `nsh run`: `nsh test` reads a request's body into memory to show it to the
test. `ANDROID_SERIAL` selects the device, `NSH` the CLI (`nsh` by default),
`MIB` the size of the file (96 by default). Prints the times the app saw and the most memory it had.
"""

import http.server
import os
import pathlib
import subprocess
import sys
import tempfile
import threading

PORT = 8935
PACKAGE = "com.longbridge.nsh.fetchfileparts"
SIZE = int(os.environ.get("MIB", 96)) << 20
SERIAL = os.environ.get("ANDROID_SERIAL")
ADB = ["adb"] + (["-s", SERIAL] if SERIAL else [])
CHUNK = 1 << 20
EXPECTED = "same | failed | failed"
problems = []
done = threading.Event()
source = None


def in_app(script, **kwargs):
    command = ADB + ["shell", "-T", f"run-as {PACKAGE} sh -c '{script}'"]
    return subprocess.run(command, check=True, **kwargs)


class Handler(http.server.BaseHTTPRequestHandler):
    # Kept open: an answer right before the end of a connection can get lost in `adb reverse`.
    protocol_version = "HTTP/1.1"

    def do_POST(self):
        kind, _, at = self.path[1:].partition("/")
        length = self.headers.get("Content-Length")
        if length is None:
            problems.append(f"{self.path}: no Content-Length")
            self.close_connection = True
            return
        if kind == "part":
            answer = self.compare(int(at), int(length))
        elif kind == "change":
            # Far past what the app has read by now: the rest must not arrive.
            self.rfile.read(CHUNK)
            in_app(f"printf changed | dd of={self.server.file} bs=1 seek={SIZE // 2} conv=notrunc 2>/dev/null")
            got = CHUNK
            while data := self.rfile.read1(CHUNK):
                got += len(data)
                if got == int(length):
                    break
            if got == int(length):
                problems.append("a file that changed was sent to its end")
            answer = "read"
        else:
            text = self.rfile.read(int(length)).decode()
            answer = {"file": self.put_file, "times": self.report, "result": self.end}[kind](text)
        if answer is None:
            return
        body = answer.encode()
        try:
            self.send_response(200)
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)
        except ConnectionError:
            pass

    def compare(self, at, length):
        with open(source, "rb") as file:
            file.seek(at)
            left = length
            while left:
                data = self.rfile.read(min(CHUNK, left))
                if not data:
                    return None
                if data != file.read(len(data)):
                    self.close_connection = True
                    return "other bytes"
                left -= len(data)
        return "same"

    def put_file(self, directory):
        self.server.file = f"{directory}/parts.bin"
        with open(source, "rb") as file:
            in_app(f"mkdir -p {directory} && cat > {self.server.file}", stdin=file)
        return self.server.file

    def report(self, times):
        status = in_app("cat /proc/$(pidof " + PACKAGE + ")/status", capture_output=True, text=True).stdout
        print(times, *[line for line in status.splitlines() if line.startswith(("VmHWM", "VmRSS", "RssAnon"))], sep="\n")
        return "read"

    def end(self, result):
        if result != EXPECTED:
            problems.append(f"{result}, not {EXPECTED}")
        done.set()
        return "read"

    def log_message(self, *args):
        pass


def main():
    global source
    server = http.server.ThreadingHTTPServer(("127.0.0.1", PORT), Handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    subprocess.run(ADB + ["reverse", f"tcp:{PORT}", f"tcp:{PORT}"], check=True, stdout=subprocess.DEVNULL)
    with tempfile.NamedTemporaryFile() as file:
        source = file.name
        for _ in range(SIZE // CHUNK):
            file.write(os.urandom(CHUNK))
        file.flush()
        app = pathlib.Path(__file__).parent / "App.tsx"
        command = [os.environ.get("NSH", "nsh"), "run", str(app), "--target", "android"]
        with subprocess.Popen(command + (["--device", SERIAL] if SERIAL else []), stdin=subprocess.DEVNULL) as cli:
            if not done.wait(float(os.environ.get("SECONDS_LIMIT", 90))):
                problems.append("the app did not finish")
            cli.terminate()
    in_app(f"rm -f {getattr(server, 'file', '')}")
    subprocess.run(ADB + ["reverse", "--remove", f"tcp:{PORT}"], stdout=subprocess.DEVNULL)
    print(*(problems or ["passed"]), sep="\n")
    return bool(problems)


if __name__ == "__main__":
    sys.exit(main())
