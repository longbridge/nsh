"""Run under xvfb-run -a dbus-run-session after packaging App.tsx.

Pass the packaged executable with the Linux runner under test as argv[1].
Requires Python GObject. The watcher exists only on the private bus.
"""
import os
import subprocess
import sys
import tempfile
import time
from pathlib import Path

from gi.repository import Gio, GLib

watcher = "org.kde.StatusNotifierWatcher"
path = "/StatusNotifierWatcher"
properties = "org.freedesktop.DBus.Properties"
bus = Gio.bus_get_sync(Gio.BusType.SESSION)
assert not bus.call_sync("org.freedesktop.DBus", "/org/freedesktop/DBus",
                         "org.freedesktop.DBus", "NameHasOwner",
                         GLib.Variant("(s)", (watcher,)), None,
                         Gio.DBusCallFlags.NONE, 1000, None).unpack()[0]
xml = f"""<node>
<interface name="{watcher}">
  <method name="RegisterStatusNotifierItem"><arg type="s" direction="in"/></method>
</interface>
<interface name="{properties}">
  <method name="Get"><arg type="s" direction="in"/><arg type="s" direction="in"/>
    <arg type="v" direction="out"/></method>
</interface>
</node>"""
pending = []


def call(conn, sender, obj, interface, method, params, invocation):
    if method == "RegisterStatusNotifierItem":
        invocation.return_value(None)
    else:
        assert params.unpack() == (watcher, "IsStatusNotifierHostRegistered")
        pending.append(invocation)


def reply(index, active):
    pending.pop(index).return_value(GLib.Variant("(v)", (GLib.Variant("b", active),)))


def signal(name):
    bus.emit_signal(None, path, watcher, "StatusNotifierHost" + name, None)


def wait(condition):
    context = GLib.MainContext.default()
    deadline = time.monotonic() + 4
    while not condition():
        assert time.monotonic() < deadline, log.read_text()[-1500:]
        context.iteration(False)
        time.sleep(.005)


def events():
    return [line.split("tray:")[-1].strip() for line in log.read_text().splitlines()
            if "js: tray:" in line]


for interface in Gio.DBusNodeInfo.new_for_xml(xml).interfaces:
    bus.register_object(path, interface, call, None, None)

for connected in (False, True):
    with tempfile.TemporaryDirectory() as home:
        env = dict(os.environ, HOME=home, GDK_BACKEND="x11", XDG_DATA_HOME=home,
                   XDG_CONFIG_HOME=home, XDG_STATE_HOME=home, XDG_CACHE_HOME=home)
        if not connected:
            env["DBUS_SESSION_BUS_ADDRESS"] = "unix:path=" + home + "/absent"
        log = Path(home) / "output"
        with log.open("w") as out:
            app = subprocess.Popen([sys.argv[1]], env=env, stdout=out, stderr=out)
        try:
            wait(lambda: "ready" in events())
            expected = ["down", "ready"]
            assert events() == expected, events()
            if connected:
                owner = Gio.bus_own_name_on_connection(bus, watcher, Gio.BusNameOwnerFlags.NONE, None, None)
                wait(lambda: len(pending) == 1)
                reply(0, True)
                expected.append("up")
                wait(lambda: events() == expected)
                signal("Unregistered")
                wait(lambda: len(pending) == 1)
                reply(0, False)
                expected.append("down")
                wait(lambda: events() == expected)
                signal("Unregistered")
                wait(lambda: len(pending) == 1)
                signal("Registered")
                wait(lambda: len(pending) == 2)
                reply(1, True)
                expected.append("up")
                wait(lambda: events() == expected)
                reply(0, False)
                time.sleep(.2)
                assert events() == expected, events()
                Gio.bus_unown_name(owner)
                expected.append("down")
                wait(lambda: events() == expected)
            print("PASS", "private bus" if connected else "no bus", events())
        finally:
            app.terminate()
            app.wait(timeout=5)
