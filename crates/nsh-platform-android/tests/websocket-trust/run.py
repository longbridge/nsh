#!/usr/bin/env python3
"""Build and run the check that a WebSocket's certificates are trusted as the app's network security config says, against the local dev runtime."""
import os
from pathlib import Path
import shutil
import subprocess
import zipfile

ROOT = Path(__file__).resolve().parents[4]
SDK = Path(os.environ.get("ANDROID_HOME") or os.environ["ANDROID_SDK_ROOT"])
TOOLS = sorted((SDK / "build-tools").iterdir())[-1]
OUT = ROOT / ".nsh" / "android-websocket-trust"
RUNTIME = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target")) / "android" / "debug-dev"
JAVA = Path(os.environ["JAVA_HOME"]) / "bin" if "JAVA_HOME" in os.environ else None


def run(*args, **kwargs):
    return subprocess.run([str(arg) for arg in args], check=True, **kwargs)


def jdk(name):
    return JAVA / name if JAVA else name


# `trusted.test` trusts the CA made below and nothing else; every other host has Android's default.
CONFIG = """<?xml version="1.0" encoding="utf-8"?>
<network-security-config>
    <domain-config>
        <domain>trusted.test</domain>
        <trust-anchors>
            <certificates src="@raw/test_ca" />
        </trust-anchors>
    </domain-config>
</network-security-config>
"""

shutil.rmtree(OUT, ignore_errors=True)
for name in ["classes", "dex", "res/xml", "res/raw"]:
    (OUT / name).mkdir(parents=True)
(OUT / "res" / "xml" / "network_security.xml").write_text(CONFIG)

# A CA and a server's certificate it signed, valid since yesterday for a device whose clock is behind.
keys = ["-keystore", OUT / "certificates.jks", "-storepass", "android", "-keypass", "android"]
rsa = ["-keyalg", "RSA", "-keysize", "2048", "-validity", "365", "-startdate", "-1d"]
run(jdk("keytool"), "-genkeypair", *keys, *rsa, "-alias", "ca", "-dname", "CN=NSH test CA", "-ext", "bc:c=ca:true")
run(jdk("keytool"), "-exportcert", *keys, "-alias", "ca", "-file", OUT / "res" / "raw" / "test_ca.der")
run(jdk("keytool"), "-genkeypair", *keys, *rsa, "-alias", "server", "-dname", "CN=trusted.test")
run(jdk("keytool"), "-certreq", *keys, "-alias", "server", "-file", OUT / "server.csr")
run(jdk("keytool"), "-gencert", *keys, "-alias", "ca", "-validity", "365", "-startdate", "-1d", "-ext", "eku=serverAuth", "-ext", "san=dns:trusted.test,dns:other.test", "-infile", OUT / "server.csr", "-outfile", OUT / "server.der")

android_jar = SDK / "platforms" / "android-35" / "android.jar"
source = Path(__file__).resolve().parent.parent / "java" / "com" / "longbridge" / "nsh" / "WebSocketTrustRegression.java"
run(jdk("javac"), "--release", "17", "-encoding", "UTF-8", "-cp", os.pathsep.join(map(str, [android_jar, RUNTIME / "classes.jar"])), "-d", OUT / "classes", source)
run(jdk("jar"), "cf", OUT / "tests.jar", "-C", OUT / "classes", ".")
run(TOOLS / "d8", "--min-api", "26", "--lib", android_jar, "--output", OUT / "dex", RUNTIME / "classes.jar", OUT / "tests.jar")
run(TOOLS / "aapt2", "compile", "--dir", OUT / "res", "-o", OUT / "res.zip")
run(TOOLS / "aapt2", "link", "-I", android_jar, "--manifest", Path(__file__).with_name("AndroidManifest.xml"), "-o", OUT / "unsigned.apk", OUT / "res.zip")
with zipfile.ZipFile(OUT / "unsigned.apk", "a", compression=zipfile.ZIP_DEFLATED, compresslevel=1) as apk:
    apk.write(OUT / "dex" / "classes.dex", "classes.dex")
    apk.write(OUT / "server.der", "assets/server.der")
    apk.write(OUT / "res" / "raw" / "test_ca.der", "assets/test_ca.der")
key = OUT / "debug.jks"
run(jdk("keytool"), "-genkeypair", "-keystore", key, "-storepass", "android", "-keypass", "android", "-alias", "androiddebugkey", "-dname", "CN=Android Debug,O=Android,C=US", *rsa)
run(TOOLS / "zipalign", "-f", "4", OUT / "unsigned.apk", OUT / "aligned.apk")
run(TOOLS / "apksigner", "sign", "--ks", key, "--ks-pass", "pass:android", "--key-pass", "pass:android", "--out", OUT / "test.apk", OUT / "aligned.apk")
adb = [SDK / "platform-tools" / "adb"]
if os.environ.get("ANDROID_SERIAL"):
    adb += ["-s", os.environ["ANDROID_SERIAL"]]
PACKAGE = "com.longbridge.nsh.websockettrustchecks"
run(*adb, "install", "-r", "-t", OUT / "test.apk")
try:
    result = run(*adb, "shell", "am", "instrument", "-w", "-r", f"{PACKAGE}/com.longbridge.nsh.WebSocketTrustRegression", capture_output=True, text=True)
finally:
    run(*adb, "uninstall", PACKAGE)
print(result.stdout)
if "WebSocketTrustRegression: PASS" not in result.stdout or "INSTRUMENTATION_CODE: -1" not in result.stdout:
    raise SystemExit("WebSocket trust regression failed")
