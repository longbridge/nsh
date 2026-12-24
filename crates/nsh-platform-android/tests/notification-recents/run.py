#!/usr/bin/env python3
"""Build and run the check that Android bringing the app back does not report a notification press again, against the local dev runtime.

AppActivity and DevActivity are started by a press, killed in the background and opened again, as from the launcher or
Recents. This needs the process to end, so it drives the activities over adb rather than from an instrumentation.
"""
import os
from pathlib import Path
import re
import subprocess
import time
import zipfile

ROOT = Path(__file__).resolve().parents[4]
SDK = Path(os.environ.get("ANDROID_HOME") or os.environ["ANDROID_SDK_ROOT"])
TOOLS = sorted((SDK / "build-tools").iterdir())[-1]
OUT = ROOT / ".nsh" / "android-notification-recents"
RUNTIME = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target")) / "android" / "debug-dev"
JAVA = Path(os.environ["JAVA_HOME"]) / "bin" if "JAVA_HOME" in os.environ else None


def run(*args, **kwargs):
    return subprocess.run([str(arg) for arg in args], check=True, **kwargs)


def jdk(name):
    return JAVA / name if JAVA else name


OUT.mkdir(parents=True, exist_ok=True)
(OUT / "classes").mkdir(exist_ok=True)
(OUT / "dex").mkdir(exist_ok=True)
android_jar = SDK / "platforms" / "android-35" / "android.jar"
source = Path(__file__).resolve().parent.parent / "java" / "com" / "longbridge" / "nsh" / "NotificationRecentsProbe.java"
run(jdk("javac"), "--release", "17", "-encoding", "UTF-8", "-cp", os.pathsep.join(map(str, [android_jar, RUNTIME / "classes.jar"])), "-d", OUT / "classes", source)
run(jdk("jar"), "cf", OUT / "tests.jar", "-C", OUT / "classes", ".")
run(TOOLS / "d8", "--min-api", "26", "--lib", android_jar, "--output", OUT / "dex", RUNTIME / "classes.jar", OUT / "tests.jar")
run(TOOLS / "aapt2", "link", "-I", android_jar, "--manifest", Path(__file__).with_name("AndroidManifest.xml"), "-o", OUT / "unsigned.apk")
with zipfile.ZipFile(OUT / "unsigned.apk", "a", compression=zipfile.ZIP_DEFLATED, compresslevel=1) as apk:
    apk.write(OUT / "dex" / "classes.dex", "classes.dex")
    for library in (RUNTIME / "lib").glob("*/libnsh.so"):
        apk.write(library, "lib/" + library.relative_to(RUNTIME / "lib").as_posix())
key = OUT / "debug.jks"
if not key.exists():
    run(jdk("keytool"), "-genkeypair", "-keystore", key, "-storepass", "android", "-keypass", "android", "-alias", "androiddebugkey", "-dname", "CN=Android Debug,O=Android,C=US", "-keyalg", "RSA", "-keysize", "2048", "-validity", "3650")
run(TOOLS / "zipalign", "-f", "4", OUT / "unsigned.apk", OUT / "aligned.apk")
run(TOOLS / "apksigner", "sign", "--ks", key, "--ks-pass", "pass:android", "--key-pass", "pass:android", "--out", OUT / "test.apk", OUT / "aligned.apk")
adb = [SDK / "platform-tools" / "adb"]
if os.environ.get("ANDROID_SERIAL"):
    adb += ["-s", os.environ["ANDROID_SERIAL"]]
PACKAGE = "com.longbridge.nsh.recentschecks"
FROM_RECENTS = 0x00100000  # Intent.FLAG_ACTIVITY_LAUNCHED_FROM_HISTORY
NEW_TASK, SINGLE_TOP = 0x10000000, 0x20000000


def shell(*args):
    return run(*adb, "shell", *args, capture_output=True, text=True).stdout.strip()


def process():
    return subprocess.run([*map(str, adb), "shell", "pidof", PACKAGE], capture_output=True, text=True).stdout.strip()


def wait(what, done):
    deadline = time.monotonic() + 30
    while time.monotonic() < deadline:
        value = done()
        if value:
            return value
        time.sleep(0.2)
    raise SystemExit(f"timed out: {what}")


def start(activity, pressed=False, flags=NEW_TASK):
    """Opens `activity` as the launcher does, or a press of a notification; the presses its process then reported
    and whether the system restored the activity."""
    shell("logcat", "-c")
    press = ["--es", "com.longbridge.nsh.NOTIFICATION", "one"] if pressed else []
    shell("am", "start", "-a", "android.intent.action.MAIN", "-c", "android.intent.category.LAUNCHER",
          "-f", hex(flags), "-n", f"{PACKAGE}/com.longbridge.nsh.{activity}", *press)
    line = wait(f"{activity} shows", lambda: re.search(rf"{activity} presses=(\d+) restored=(\w+)",
                                                       shell("logcat", "-d", "-s", "nsh-recents")))
    return int(line.group(1)), line.group(2) == "true"


def kill():
    """Ends the process in the background, as the system does for memory: its task and activity stay."""
    shell("input", "keyevent", "KEYCODE_HOME")

    def gone():
        shell("am", "kill", PACKAGE)
        return not process()

    wait("the process ends", gone)


failed = []


def check(name, result, want, restored):
    got, was_restored = result
    if was_restored != restored:
        raise SystemExit(f"{name}: the activity was {'' if was_restored else 'not '}restored, so this checks nothing")
    print(f"{'PASS' if got == want else 'FAIL'} {name}: {got} presses, expected {want}")
    if got != want:
        failed.append(name)


run(*adb, "install", "-r", "-t", OUT / "test.apk")
try:
    for activity in ["AppActivity", "DevActivity"]:
        shell("am", "force-stop", PACKAGE)
        check(f"{activity} started by a press", start(activity, pressed=True), 1, restored=False)
        kill()
        check(f"{activity} opened again after its process was killed", start(activity), 0, restored=True)
        kill()
        check(f"{activity} pressed after its process was killed",
              start(activity, pressed=True, flags=NEW_TASK | SINGLE_TOP), 1, restored=True)
        shell("am", "force-stop", PACKAGE)
        check(f"{activity} finished, opened again from Recents",
              start(activity, pressed=True, flags=NEW_TASK | FROM_RECENTS), 0, restored=False)
finally:
    run(*adb, "uninstall", PACKAGE)
if failed:
    raise SystemExit("Notification presses were reported again")
