#!/usr/bin/env python3
"""Build and run the check that Android bringing the app back does not report a notification press or a link again, that the app's icon leaves a page above the app open, that one activity runs the app whatever opens it, and that only the intent of one of NSH's notifications is a press, against the local dev runtime.

AppActivity and DevActivity are started by a press or a link, killed in the background and opened again, as from the
launcher or Recents, or finished and opened again from Recents. This needs the process to end, so it drives the
activities over adb rather than from an instrumentation.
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
OUT = ROOT / ".nsh" / "android-recents"
RUNTIME = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target")) / "android" / "debug-dev"
JAVA = Path(os.environ["JAVA_HOME"]) / "bin" if "JAVA_HOME" in os.environ else None


def run(*args, **kwargs):
    return subprocess.run([str(arg) for arg in args], check=True, **kwargs)


def jdk(name):
    return JAVA / name if JAVA else name


OUT.mkdir(parents=True, exist_ok=True)
(OUT / "classes").mkdir(exist_ok=True)
android_jar = SDK / "platforms" / "android-35" / "android.jar"
source = Path(__file__).resolve().parent.parent / "java" / "com" / "longbridge" / "nsh" / "RecentsProbe.java"
run(jdk("javac"), "--release", "17", "-encoding", "UTF-8", "-cp", os.pathsep.join(map(str, [android_jar, RUNTIME / "classes.jar"])), "-d", OUT / "classes", source)
key = OUT / "debug.jks"
if not key.exists():
    run(jdk("keytool"), "-genkeypair", "-keystore", key, "-storepass", "android", "-keypass", "android", "-alias", "androiddebugkey", "-dname", "CN=Android Debug,O=Android,C=US", "-keyalg", "RSA", "-keysize", "2048", "-validity", "3650")
# The task affinity by version, as `nsh package` writes it (`task_affinity_resources` in crates/nsh-cli/src/android.rs).
resources = []
for values, affinity in [("values", ""), ("values-v30", "com.longbridge.nsh.recentschecks")]:
    (OUT / values).mkdir(exist_ok=True)
    xml = OUT / values / "nsh_task_affinity.xml"
    xml.write_text(f'<resources><string name="nsh_task_affinity">{affinity}</string></resources>')
    run(TOOLS / "aapt2", "compile", xml, "-o", OUT)
    resources.append(OUT / f"{values}_nsh_task_affinity.arsc.flat")
for name, manifest in [("test", "AndroidManifest.xml"), ("sender", "SenderManifest.xml")]:
    dex = OUT / name
    dex.mkdir(exist_ok=True)
    # The app does not have the sender's class `Strange`.
    classes = [path for path in (OUT / "classes").rglob("*.class") if name == "sender" or not path.name.startswith("Strange")]
    run(TOOLS / "d8", "--min-api", "26", "--lib", android_jar, "--output", dex, RUNTIME / "classes.jar", *classes)
    run(TOOLS / "aapt2", "link", "-I", android_jar, *resources, "--manifest", Path(__file__).with_name(manifest), "-o", OUT / "unsigned.apk")
    with zipfile.ZipFile(OUT / "unsigned.apk", "a", compression=zipfile.ZIP_DEFLATED, compresslevel=1) as apk:
        apk.write(dex / "classes.dex", "classes.dex")
        for library in (RUNTIME / "lib").glob("*/libnsh.so") if name == "test" else []:
            apk.write(library, "lib/" + library.relative_to(RUNTIME / "lib").as_posix())
    run(TOOLS / "zipalign", "-f", "4", OUT / "unsigned.apk", OUT / "aligned.apk")
    run(TOOLS / "apksigner", "sign", "--ks", key, "--ks-pass", "pass:android", "--key-pass", "pass:android", "--out", OUT / f"{name}.apk", OUT / "aligned.apk")
adb = [SDK / "platform-tools" / "adb"]
if os.environ.get("ANDROID_SERIAL"):
    adb += ["-s", os.environ["ANDROID_SERIAL"]]
PACKAGE, SENDER = "com.longbridge.nsh.recentschecks", "com.longbridge.nsh.recentssender"
NEW_TASK, SINGLE_TOP, CLEAR_TOP = 0x10000000, 0x20000000, 0x04000000
NEW_DOCUMENT, MULTIPLE_TASK = 0x00080000, 0x08000000
ICON = NEW_TASK | 0x00200000  # `RESET_TASK_IF_NEEDED`, as the launcher asks.
SHEET = NEW_DOCUMENT | MULTIPLE_TASK  # The system's share sheet adds these.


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


LAUNCH = ["-a", "android.intent.action.MAIN", "-c", "android.intent.category.LAUNCHER"]
MARK = "com.longbridge.nsh.NOTIFICATION_MARK"
UNMARKED = ["--es", "com.longbridge.nsh.NOTIFICATION", "one"]
PRESS = [*UNMARKED, "--es", MARK, "recents"]  # The mark `RecentsProbe` sets.
LINK = ["-a", "android.intent.action.VIEW", "-d", "recents://one"]
TEXT = ["-a", "android.intent.action.SEND", "-t", "text/plain", "--es", "android.intent.extra.TEXT", "one"]
PICTURE = ["-a", "android.intent.action.SEND", "-t", "image/png"]  # `RecentsProbe$Sender` adds it.


def said():
    """What the probe logged since the last `start`."""
    return shell("logcat", "-d", "-s", "nsh-recents").rpartition(mark)[2]


def crashes():
    """How often an app crashed since the last `start`. The system may open it again at once, as if nothing happened."""
    return shell("logcat", "-d", "-s", "nsh-recents", "AndroidRuntime:E").rpartition(mark)[2].count("FATAL EXCEPTION")


def start(activity, intent=LAUNCH, flags=NEW_TASK, package=PACKAGE):
    """Opens `activity` with `intent`, by default as the launcher does; the activity that then shows, with the presses,
    links and shares its process reported and the apps it ran, and whether the system restored it."""
    global mark
    # `logcat -c` clears nothing on the emulators of Android 9 and 11.
    mark = f"start {time.monotonic_ns()}"
    shell("log", "-t", "nsh-recents", mark)
    shell("am", "start", *intent, "-f", hex(flags), "-n", f"'{package}/com.longbridge.nsh.{activity}'")
    line = wait(f"{activity} opens",
                lambda: re.search(r"(\w+) presses=(\d+) links=(\d+) shares=(\d+) apps=(\d+) restored=(\w+)", said()))
    counts = dict(zip(["presses", "links", "shares", "apps"], map(int, line.groups()[1:5])))
    return {"shown": line.group(1), **counts}, line.group(6) == "true"


def send(activity, intent, flags=0, *more):
    """Opens `activity` with `intent` from another app, by default in that app's task."""
    shell("am", "force-stop", SENDER)
    return start("RecentsProbe$Sender", [*intent, "--es", "opens", f"com.longbridge.nsh.{activity}",
                                         "--ei", "flags", str(flags), *more], package=SENDER)


def home():
    shell("input", "keyevent", "KEYCODE_HOME")


def kill():
    """Ends the process in the background, as the system does for memory: its task and activity stay."""
    home()

    def gone():
        shell("am", "kill", PACKAGE)
        return not process()

    wait("the process ends", gone)


failed = []


def check(name, result, count, want, restored=False):
    counts, was_restored = result
    got = counts[count]
    if was_restored != restored:
        raise SystemExit(f"{name}: the activity was {'' if was_restored else 'not '}restored, so this checks nothing")
    print(f"{'PASS' if got == want else 'FAIL'} {name}: {got} {count}, expected {want}")
    if got != want:
        failed.append(name)


def below_a_page(name, activity):
    """Checks that the icon shows the page above the app again."""
    start("RecentsProbe$Above")
    home()
    result = start(activity)
    check(f"{name} and below a page, opened by its icon", result, "shown", "Page")
    check(f"{name} and below a page, opened by its icon", result, "apps", 1)


for name in ["test", "sender"]:
    run(*adb, "install", "-r", "-t", OUT / f"{name}.apk")
try:
    # `opener` takes the links and shares for the activity.
    for activity, other, opener in [("AppActivity", "DevActivity", "OpenActivity"),
                                    ("DevActivity", "AppActivity", "OpenDevActivity")]:
        shell("pm", "enable", f"{PACKAGE}/com.longbridge.nsh.{activity}")
        shell("pm", "disable", f"{PACKAGE}/com.longbridge.nsh.{other}")
        # What each opens, and the count of the probe's log it adds one to.
        for what, (count, opened, intent) in {
            "press": ("presses", activity, [*LAUNCH, *PRESS]),
            "link": ("links", opener, LINK),
        }.items():
            shell("am", "force-stop", PACKAGE)
            check(f"{activity} started by a {what}", start(opened, intent), count, 1)
            kill()
            check(f"{activity} started by a {what}, opened again after its process was killed", start(activity),
                  count, 0, restored=True)
            kill()
            start(opened, intent, NEW_TASK | SINGLE_TOP)
            # The system makes the activity again first, and may hand it the link only once it shows.
            name = f"{activity} opened by a {what} after its process was killed"
            wait(name, lambda: "restored=true" in said() and re.search(rf"{count}=1 ", said()))
            print(f"PASS {name}")
            shell("am", "force-stop", PACKAGE)
            start(opened, intent)
            name = f"{activity} started by a {what} and finished, opened again from Recents"
            result = start("RecentsProbe$Again")
            check(name, result, "apps", 2)
            check(name, result, count, 1)
        button = ["--es", "com.longbridge.nsh.NOTIFICATION_ACTION", "yes"]
        for what, intent in {
            "no mark": UNMARKED,
            "no mark and a button": [*UNMARKED, *button],
            "another mark": [*UNMARKED, *button, "--es", MARK, "other"],
        }.items():
            shell("am", "force-stop", PACKAGE)
            check(f"{activity} started by a notification's intent with {what}", start(activity, [*LAUNCH, *intent]),
                  "presses", 0)
        for what, starts in {
            "its icon": [(activity, LAUNCH)],
            "its icon and opened by a link": [(activity, LAUNCH), (opener, LINK)],
            "nsh run": [(activity, [])],  # It names the activity and nothing else: the icon's intent is another one.
        }.items():
            shell("am", "force-stop", PACKAGE)
            for opened, intent in starts:
                start(opened, intent)
            below_a_page(f"{activity} started by {what}", activity)
        # For the intent that started a task the system only brings that back as it is, unless there is `CLEAR_TOP`.
        for browser, flags in {"Firefox": NEW_TASK, "Chrome": NEW_TASK | CLEAR_TOP}.items():
            shell("am", "force-stop", PACKAGE)
            start(opener, LINK, flags)
            start("RecentsProbe$Above")
            home()
            name = f"{activity} started by a link and below a page, opened by the same link as {browser} does"
            start(opener, LINK, flags)
            # On Android 11 the page may show for a moment first.
            line = wait(name, lambda: re.search(rf"{activity} .*links=(\d+) .*apps=(\d+)", said()))
            result = {"shown": activity, "links": int(line.group(1)), "apps": int(line.group(2))}, False
            check(name, result, "shown", activity)
            check(name, result, "links", 2)
            check(name, result, "apps", 1)
        ways = {
            "a link": ("links", lambda: start(opener, LINK)),
            "a link for a document's task": ("links", lambda: start(opener, LINK, NEW_TASK | NEW_DOCUMENT)),
            "a link in another app's task": ("links", lambda: send(opener, LINK)),
            "a link in the task of an app that finishes":
                ("links", lambda: send(opener, LINK, 0, "--ez", "finishes", "true")),
            "a link that names it": ("links", lambda: start(activity, LINK)),
            "a link that names it, for a document's task":
                ("links", lambda: start(activity, LINK, NEW_TASK | NEW_DOCUMENT)),
            "a link that names it, for one of many tasks":
                ("links", lambda: start(activity, LINK, NEW_TASK | MULTIPLE_TASK)),
            "a link that names it, in another app's task": ("links", lambda: send(activity, LINK)),
            "a press": ("presses", lambda: start(activity, [*LAUNCH, *PRESS], NEW_TASK | SINGLE_TOP | CLEAR_TOP)),
            "a press with an SDK's intent": ("presses", lambda: start(activity, PRESS)),
        }
        if activity == "AppActivity":  # `nsh run` takes no shares.
            ways["a share"] = ("shares", lambda: send(opener, TEXT, SHEET))
        for what, (count, opens) in ways.items():
            for below in [True, False]:
                shell("am", "force-stop", PACKAGE)
                if below:
                    start(activity)
                    start("RecentsProbe$Above")
                result = opens()
                name = f"{activity} {'below a page, opened' if below else 'started'} by {what}"
                check(name, result, "shown", activity)
                check(name, result, count, 1)
                check(name, result, "apps", 1)
                # It is the one the icon brings back.
                home()
                check(f"{name}, opened by its icon", start(activity), "apps", 1)
            below_a_page(name, activity)
        # The second comes while the process starts.
        shell("am", "force-stop", PACKAGE)
        send(opener, LINK, NEW_TASK, "--ez", "twice", "true")
        name = f"{activity} started by two links at once"
        wait(name, lambda: "links=2 " in said())
        print(f"PASS {name}")
        for what, opened, flags in [("a link", opener, NEW_TASK),
                                    ("a link that names it, for a document's task", activity, NEW_TASK | NEW_DOCUMENT)]:
            shell("am", "force-stop", PACKAGE)
            start(opened, LINK, flags)
            start("RecentsProbe$Anew")
            name = f"{activity} started by {what}, made again for a configuration change"
            wait(name, lambda: re.search(rf"{activity} .*restored=true", said()))
            time.sleep(1)
            counts = re.findall(r"links=(\d+)", said())
            print(f"{'PASS' if counts[-1] == '1' else 'FAIL'} {name}: {counts[-1]} links, expected 1")
            if counts[-1] != "1":
                failed.append(name)
        # Another app's page does not open in the app's task, nor the app in that app's.
        for below in [False, True]:
            for package in [PACKAGE, SENDER]:
                shell("am", "force-stop", package)
            if below:
                start(activity)
            shell("am", "start", "-W", "-f", hex(NEW_TASK), "-n", f"'{SENDER}/com.longbridge.nsh.RecentsProbe$Page'")
            home()
            name = f"{activity} {'open' if below else 'closed'}, another app's page of its affinity open, opened by its icon"
            shell("am", "start", *LAUNCH, "-f", hex(ICON), "-n", f"'{PACKAGE}/com.longbridge.nsh.{activity}'")
            time.sleep(2)
            shown = re.search(r"ResumedActivity.*?\{\S+ \S+ (\S+)", shell("dumpsys", "activity", "activities")).group(1)
            check(name, ({"shown": shown}, False), "shown", f"{PACKAGE}/com.longbridge.nsh.{activity}")
        shell("am", "force-stop", PACKAGE)
        shell("am", "force-stop", SENDER)
        shell("am", "start", "-W", "-f", hex(NEW_TASK), "-n", f"'{SENDER}/com.longbridge.nsh.RecentsProbe$Page'")
        name = f"{activity} started by a link, with another app's task of its affinity open"
        result = start(opener, LINK)
        check(name, result, "shown", activity)
        check(name, result, "links", 1)
        check(name, result, "apps", 1)
        shell("am", "force-stop", SENDER)
        if activity == "AppActivity":
            # The app cannot read these, and still shows.
            for what, more in {
                "a file its sender takes back": ["--ez", "revokes", "true"],
                "a share of a class it does not have": ["--ez", "strange", "true"],
            }.items():
                for below in [True, False]:
                    shell("am", "force-stop", PACKAGE)
                    if below:
                        start(activity)
                        start("RecentsProbe$Above")
                    result = send(opener, PICTURE, 0, *more)
                    name = f"{activity} {'below a page, opened' if below else 'started'} by {what}"
                    check(name, result, "shown", activity)
                    check(name, result, "apps", 1)
                    check(name, ({"crashes": crashes()}, False), "crashes", 0)
            # Its sender lets only the activity it opens read the file.
            for what, more in {
                "a shared file": [],
                "a shared file in the clip alone": ["--ez", "clip", "true"],
            }.items():
                for below in [False, True]:
                    shell("am", "force-stop", PACKAGE)
                    if below:
                        start(activity)
                        start("RecentsProbe$Above")
                    send(opener, PICTURE, 0, *more)
                    name = f"the app{' below a page' if below else ''} reads {what}"
                    wait(name, lambda: "nsh-recents: link" in said())
                    print(f"PASS {name}")
finally:
    for package in [PACKAGE, SENDER]:
        run(*adb, "uninstall", package)
if failed:
    raise SystemExit(f"{len(failed)} checks failed")
