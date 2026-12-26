#!/usr/bin/env python3
"""Build and run the check of what a pick takes of a picker's answer, with a second app to pick from, against the local dev runtime."""
import os
from pathlib import Path
import subprocess
import zipfile

ROOT = Path(__file__).resolve().parents[4]
SDK = Path(os.environ.get("ANDROID_HOME") or os.environ["ANDROID_SDK_ROOT"])
TOOLS = sorted((SDK / "build-tools").iterdir())[-1]
OUT = ROOT / ".nsh" / "android-picker-grants"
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
source = Path(__file__).resolve().parent.parent / "java" / "com" / "longbridge" / "nsh" / "PickerGrantsRegression.java"
run(jdk("javac"), "--release", "17", "-encoding", "UTF-8", "-cp", os.pathsep.join(map(str, [android_jar, RUNTIME / "classes.jar"])), "-d", OUT / "classes", source)
run(jdk("jar"), "cf", OUT / "tests.jar", "-C", OUT / "classes", ".")
run(TOOLS / "d8", "--min-api", "26", "--lib", android_jar, "--output", OUT / "dex", RUNTIME / "classes.jar", OUT / "tests.jar")
key = OUT / "debug.jks"
if not key.exists():
    run(jdk("keytool"), "-genkeypair", "-keystore", key, "-storepass", "android", "-keypass", "android", "-alias", "androiddebugkey", "-dname", "CN=Android Debug,O=Android,C=US", "-keyalg", "RSA", "-keysize", "2048", "-validity", "3650")


def package(name, manifest, libraries):
    unsigned, aligned, signed = (OUT / f"{name}-{step}.apk" for step in ["unsigned", "aligned", "test"])
    run(TOOLS / "aapt2", "link", "-I", android_jar, "--manifest", manifest, "-o", unsigned)
    with zipfile.ZipFile(unsigned, "a", compression=zipfile.ZIP_DEFLATED, compresslevel=1) as apk:
        apk.write(OUT / "dex" / "classes.dex", "classes.dex")
        for library in libraries:
            apk.write(library, "lib/" + library.relative_to(RUNTIME / "lib").as_posix())
    run(TOOLS / "zipalign", "-f", "4", unsigned, aligned)
    run(TOOLS / "apksigner", "sign", "--ks", key, "--ks-pass", "pass:android", "--key-pass", "pass:android", "--out", signed, aligned)
    return signed


app = package("app", Path(__file__).with_name("AndroidManifest.xml"), (RUNTIME / "lib").glob("*/libnsh.so"))
other = package("other", Path(__file__).parent / "other" / "AndroidManifest.xml", [])
adb = [SDK / "platform-tools" / "adb"]
if os.environ.get("ANDROID_SERIAL"):
    adb += ["-s", os.environ["ANDROID_SERIAL"]]
PACKAGE = "com.longbridge.nsh.pickerchecks"
# The other app first: it defines the permission the app holds.
run(*adb, "install", "-r", "-t", other)
try:
    run(*adb, "install", "-r", "-g", "-t", app)
    result = run(*adb, "shell", "am", "instrument", "-w", "-r", f"{PACKAGE}/com.longbridge.nsh.PickerGrantsRegression", capture_output=True, text=True)
finally:
    subprocess.run([*map(str, adb), "uninstall", PACKAGE])
    run(*adb, "uninstall", f"{PACKAGE}.other")
print(result.stdout)
if "PickerGrantsRegression: PASS" not in result.stdout or "INSTRUMENTATION_CODE: -1" not in result.stdout:
    raise SystemExit("Picker grants regression failed")
