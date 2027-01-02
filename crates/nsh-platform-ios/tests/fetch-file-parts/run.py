#!/usr/bin/env python3
"""Sends parts of a large file from an app in an iOS simulator and checks what arrives.

With `nsh run`: `nsh test` reads a request's body into memory to show it to the
test. `DEVICE` selects a simulator, which stays booted (a headless one by
default), `NSH` the CLI (`nsh` by default), `MIB` the size of the file (96 by
default). Prints the times the app saw and the most memory it had.
"""

import http.server
import os
import pathlib
import re
import shutil
import subprocess
import sys
import tempfile
import threading
import time

PORT = 8936
SIZE = int(os.environ.get("MIB", 96)) << 20
DEVICE = os.environ.get("DEVICE")
CHUNK = 1 << 20
EXPECTED = "same | AbortError | failed | failed"
THREAD = "nsh-net-body"
problems = []
done = threading.Event()
stalled = threading.Event()
canceled = threading.Event()
source = None


def output(*command):
    return subprocess.run(command, capture_output=True, text=True).stdout


class Handler(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def do_POST(self):
        kind, *part = self.path[1:].split("/")
        length = self.headers.get("Content-Length")
        if length is None or "Transfer-Encoding" in self.headers:
            problems.append(f"{self.path}: not sent at its length")
            self.close_connection = True
            return
        length = int(length)
        if part and length != int(part[1]):
            problems.append(f"{self.path}: Content-Length {length}")
        if kind == "moved":
            self.compare(int(part[0]), length)
            self.answer("", 307, Location=self.path.replace("moved", "part"))
        elif kind == "part":
            answer = self.compare(int(part[0]), length)
            if answer:
                self.answer(answer)
        elif kind == "stall":
            self.rfile.read(CHUNK)
            stalled.set()
            # The app has as much on the way as fits, and its thread waits.
            canceled.wait(30)
            if self.rest(length):
                problems.append("a canceled request was sent to its end")
            self.close_connection = True
        elif kind == "change":
            # Far past what the app has read by now: the rest must not arrive.
            self.rfile.read(CHUNK)
            with open(self.server.files[0], "r+b") as file:
                file.seek(SIZE // 2)
                file.write(b"changed")
            if self.rest(length):
                problems.append("a file that changed was sent to its end")
            self.close_connection = True
        else:
            text = self.rfile.read(length).decode()
            self.answer(getattr(self, "on_" + kind)(text) or "read")

    def answer(self, text, status=200, **headers):
        body = text.encode()
        try:
            self.send_response(status)
            self.send_header("Content-Length", str(len(body)))
            for name, value in headers.items():
                self.send_header(name, value)
            self.end_headers()
            self.wfile.write(body)
        except ConnectionError:
            pass

    def rest(self, length):
        """Whether all of a body arrives whose first `CHUNK` was read."""
        got = CHUNK
        try:
            while got < length and (data := self.rfile.read1(CHUNK)):
                got += len(data)
        except ConnectionError:
            pass
        return got == length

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

    def on_files(self, directory):
        self.server.files = [f"{directory}/{name}.bin" for name in ("parts", "canceled")]
        os.makedirs(directory, exist_ok=True)
        for file in self.server.files:
            shutil.copyfile(source, file)
        # An app in a simulator is a process of this Mac.
        device = re.search(r"/Devices/([^/]+)/", directory)[1]
        self.server.pid = output("pgrep", "-f", f"/Devices/{device}/.*/nsh-ios-host").split()[0]
        return "\n".join(self.server.files)

    def on_times(self, times):
        memory = output("footprint", "-p", self.server.pid)
        print(times, *re.findall(r"phys_footprint\S*: .*", memory), sep="\n", flush=True)

    def held(self):
        """Whether a thread reads a body, and whether the canceled request's file is open."""
        threads = output("sample", self.server.pid, "1", "-mayDie")
        files = output("/usr/sbin/lsof", "-p", self.server.pid)
        return THREAD in threads, self.server.files[1] in files

    def on_stalled(self, _):
        stalled.wait(30)
        if (held := self.held()) != (True, True):
            problems.append(f"before the cancel (thread, file): {held}")

    def on_canceled(self, _):
        # The server has read nothing since: only the cancel can end the thread.
        started = time.monotonic()
        while (held := self.held()) != (False, False) and time.monotonic() - started < 10:
            pass
        if held != (False, False):
            problems.append(f"after the cancel (thread, file): {held}")
        canceled.set()

    def on_result(self, result):
        if result != EXPECTED:
            problems.append(f"{result}, not {EXPECTED}")
        done.set()

    def log_message(self, *args):
        pass


def main():
    global source
    server = http.server.ThreadingHTTPServer(("127.0.0.1", PORT), Handler)
    server.files = []
    threading.Thread(target=server.serve_forever, daemon=True).start()
    with tempfile.NamedTemporaryFile() as file:
        source = file.name
        for _ in range(SIZE // CHUNK):
            file.write(os.urandom(CHUNK))
        file.flush()
        app = pathlib.Path(__file__).parent / "App.tsx"
        command = [os.environ.get("NSH", "nsh"), "run", str(app), "--target", "ios"]
        command += ["--silent", "--device", DEVICE] if DEVICE else ["--headless"]
        with subprocess.Popen(command, stdin=subprocess.DEVNULL) as cli:
            if not done.wait(float(os.environ.get("SECONDS_LIMIT", 90))):
                problems.append("the app did not finish")
            cli.terminate()
    for path in server.files:
        pathlib.Path(path).unlink(missing_ok=True)
    print(*(problems or ["passed"]), sep="\n")
    return bool(problems)


if __name__ == "__main__":
    sys.exit(main())
