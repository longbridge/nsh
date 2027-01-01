#!/usr/bin/env python3
"""Checks on an emulator that an `AudioPlayer` plays only with the audio focus, but for a playlist in the background.

The system refuses the focus for real: during a call the emulator console makes, and by the app's `TAKE_AUDIO_FOCUS`
operation. Only the system may tell apps that the headphones were unplugged: this does as root, so it needs an emulator
image that allows `adb root`.

`ANDROID_SERIAL` selects the emulator, `NSH` the CLI (`nsh` by default).
"""

import os
import pathlib
import subprocess
import sys

APP = "com.longbridge.nsh.host"
NUMBER = "5551234"


def main():
    serial = os.environ.get("ANDROID_SERIAL")
    adb = ["adb"] + (["-s", serial] if serial else [])

    def focus(mode):
        return ["shell", "cmd", "appops", "set", APP, "TAKE_AUDIO_FOCUS", mode]

    changes = {
        "refuse": [focus("ignore")],
        "allow": [focus("allow")],
        "call": [["emu", "gsm", "call", NUMBER]],
        "hangup": [["emu", "gsm", "cancel", NUMBER]],
        "unplug": [["shell", "am", "broadcast", "-a", "android.media.AUDIO_BECOMING_NOISY"]],
        "background": [["shell", "input", "keyevent", "HOME"], focus("ignore")],
        "reset": [["emu", "gsm", "cancel", NUMBER], ["shell", "cmd", "appops", "reset", APP]],
    }
    # Android cuts the network of an app in the background within seconds, and with it the test's connection.
    exempt = ["shell", "cmd", "deviceidle", "whitelist"]

    def change(name):
        for command in changes[name]:
            subprocess.run(adb + command, check=name != "reset", stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)

    subprocess.run(adb + ["root"], check=True, stdout=subprocess.DEVNULL)
    subprocess.run(adb + ["wait-for-device"], check=True)
    if subprocess.run(adb + ["shell", "id", "-u"], check=True, capture_output=True, text=True).stdout.strip() != "0":
        sys.exit("needs a device with `adb root`: an emulator without Google Play")
    test = pathlib.Path(__file__).parent / "focus.test.tsx"
    command = [os.environ.get("NSH", "nsh"), "test", str(test), "--target", "android"]
    command += ["--device", serial] if serial else []
    subprocess.run(adb + exempt + [f"+{APP}"], check=True, stdout=subprocess.DEVNULL)
    run = subprocess.Popen(command, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
    try:
        for line in run.stdout:
            print(line, end="", flush=True)
            if "DEVICE " in line:
                change(line.split("DEVICE ")[1].split()[0])
        return run.wait()
    finally:
        change("reset")
        subprocess.run(adb + exempt + [f"-{APP}"], stdout=subprocess.DEVNULL)


if __name__ == "__main__":
    sys.exit(main())
