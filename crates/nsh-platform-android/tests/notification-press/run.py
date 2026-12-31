#!/usr/bin/env python3
"""Checks on a device that a pressed notification reports its own id when another one's id is alike.

`ANDROID_SERIAL` selects the device, `NSH` the CLI (`nsh` by default). It allows the development app to show
notifications, and presses the notification in the shade as a user does.
"""

import os
import pathlib
import re
import subprocess
import sys
import time

APP = "com.longbridge.nsh.host"
TITLE = "The first row"
DUMP = "/data/local/tmp/nsh-notification-press.xml"


def main():
    serial = os.environ.get("ANDROID_SERIAL")
    adb = ["adb"] + (["-s", serial] if serial else [])

    def shell(command):
        return subprocess.run(adb + ["shell", command], capture_output=True, text=True).stdout

    def press():
        """Presses the first row's notification where the shade shows it."""
        shell("cmd statusbar expand-notifications")
        time.sleep(1)
        screen = shell(f"uiautomator dump {DUMP} >/dev/null 2>&1; cat {DUMP}; rm -f {DUMP}")
        found = re.search(rf'text="{TITLE}"[^>]*bounds="\[(\d+),(\d+)\]\[(\d+),(\d+)\]"', screen)
        if found:
            left, top, right, bottom = map(int, found.groups())
            shell(f"input tap {(left + right) // 2} {(top + bottom) // 2}")

    test = pathlib.Path(__file__).parent / "press.test.tsx"
    command = [os.environ.get("NSH", "nsh"), "test", str(test), "--target", "android"]
    running = subprocess.Popen(command + (["--device", serial] if serial else []))
    try:
        while running.poll() is None:
            # Refused until the test installs the app; its prompt would cover the page.
            shell(f"pm grant {APP} android.permission.POST_NOTIFICATIONS 2>/dev/null")
            # The second one is shown after the first and closed; a press takes the first away.
            posted = shell("cmd notification list")
            if "|row-1O|" in posted and "|row-20|" not in posted:
                press()
            time.sleep(0.5)
        return running.returncode
    finally:
        shell("cmd statusbar collapse")


if __name__ == "__main__":
    sys.exit(main())
