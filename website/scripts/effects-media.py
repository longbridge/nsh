#!/usr/bin/env python3
"""Records the Effects wall's tiles from the running demos.

For every effect of `src/lib/effects.ts` whose demo is built, plays the demo in
Chrome, uses it as `SCENES` says and writes, to `public/effects/`:

    <id>.mp4    a short silent loop
    <id>.webp   its first frame, the tile's still: the moment the scene
                marks with `tell`
    <id>-stage.webp   for a `phone` effect: its whole screen, which its page
                      shows until the demo runs

Both are encoded as well as `MEDIA_BUDGET` there allows.

Run it after changing a demo, with the player built (`bun run play`):

    python3 scripts/effects-media.py [id ...] [--public DIR] [--out DIR]

`--public` is the folder that holds `play/` (default `public`). Needs Google
Chrome, ffmpeg (libx264), and Python's `playwright` and `Pillow`.
"""

import argparse
import base64
import functools
import http.server
import io
import json
import math
import pathlib
import re
import subprocess
import sys
import tempfile
import threading
import time

from PIL import Image, ImageChops, ImageStat
from playwright.sync_api import sync_playwright

WEBSITE = pathlib.Path(__file__).resolve().parent.parent
# The app's width in points for each `stage`, and the files' width in pixels:
# twice a tile's on the wall.
POINTS = {"phone": 390, "wide": 640}
# Demos whose wide layout needs more.
WIDER = {
    "board-columns": 900,
    "day-plan": 900,
    "drag-sidebar": 760,
    "field-trace": 1000,
    "file-rows": 800,
    "film-upload": 760,
    "folder-drop": 860,
    "incident-timeline": 880,
    "label-maker": 900,
    "name-it": 900,
    "paint-wall": 900,
    "peel-stickers": 720,
    "photo-shredder": 880,
    "photo-book": 900,
    "plant-care": 860,
    "transcript-cut": 760,
}
# The height of the phone frame on an effect's page.
PHONE_HEIGHT = 844
PIXELS = 640
FPS = 30


class Hand:
    """The pointer, moved in real time."""

    def __init__(self, page, width, height):
        self.page, self.width, self.height = page, width, height
        self.at = (width / 2, height / 2)
        self.begun = self.told = None

    def begin(self):
        """The loop starts here: what came before only prepared it."""
        self.begun = time.time()

    def tell(self):
        """The moment that tells most: the still, where the loop is entered."""
        self.told = time.time()

    def wait(self, seconds):
        self.page.wait_for_timeout(seconds * 1000)

    def path(self, seconds, point):
        """Follows `point(t)`, `t` from 0 to 1, in fractions of the stage."""
        start = time.monotonic()
        while (t := (time.monotonic() - start) / seconds) < 1:
            self.move(*point(t))
            self.page.wait_for_timeout(8)
        self.move(*point(1))

    def move(self, x, y):
        self.at = (x * self.width, y * self.height)
        self.page.mouse.move(*self.at)

    def glide(self, x, y, seconds=0.4):
        x0, y0 = self.at[0] / self.width, self.at[1] / self.height
        ease = lambda t: t * t * (3 - 2 * t)
        self.path(seconds, lambda t: (x0 + (x - x0) * ease(t), y0 + (y - y0) * ease(t)))

    def drag(self, x, y, seconds=0.6):
        self.page.mouse.down()
        self.glide(x, y, seconds)
        self.page.mouse.up()

    def press(self, target):
        self.find(target).click()

    def find(self, target):
        """A test id, or `role=name`: a control by the start of its name."""
        role, _, name = target.partition("=")
        if not name:
            return self.page.get_by_test_id(target)
        return self.page.get_by_role(role, name=re.compile("^" + re.escape(name))).first

    def on(self, target, x=0.5, y=0.5):
        """A point of a view, given in fractions of it, as one of the stage."""
        box = self.find(target).bounding_box()
        return (box["x"] + box["width"] * x) / self.width, (box["y"] + box["height"] * y) / self.height

    def hold(self, x, y):
        """Puts the pointer down there; `let_go` lifts it."""
        self.move(x, y)
        self.page.mouse.down()

    def tap(self, x, y):
        self.hold(x, y)
        self.let_go()

    def let_go(self):
        self.page.mouse.up()

    def away(self):
        self.move(0.5, 0.995)


def sway(hand):
    """Any effect that follows the pointer: once around the middle."""
    hand.path(4, lambda t: (0.5 + 0.32 * math.sin(t * math.tau), 0.5 - 0.2 * math.sin(2 * t * math.tau)))


def request(hand):
    hand.wait(0.4)
    for answer in ("Wednesday", "10 people", "$40 each or less"):
        hand.press(f"button={answer}")
        hand.wait(0.9)
        if answer == "10 people":
            hand.tell()
    hand.press("button=Look for places")
    hand.wait(2.2)


def card_page(hand):
    hand.move(0.35, 0.4)
    hand.wait(0.3)
    hand.page.mouse.click(*hand.at)
    hand.wait(1)
    hand.tell()
    hand.wait(0.8)
    hand.move(0.5, 0.1)
    hand.drag(0.5, 0.55, 0.6)
    hand.wait(1)


def pack(hand):
    hand.hold(*hand.on("tear", 0.08))
    hand.glide(*hand.on("tear", 0.55), 0.8)
    hand.tell()
    hand.glide(*hand.on("tear", 0.95), 0.6)
    hand.let_go()
    hand.away()
    hand.wait(2.4)
    for way in (0.3, -0.3):
        x, y = hand.on("top")
        hand.move(x, y)
        hand.drag(x + way, y + 0.05, 0.3)
        hand.wait(0.7)


def code(hand):
    for digit in "4872":
        hand.press(f"button={digit}")
        hand.wait(0.16)
    hand.wait(2.1)
    for digit in "4827":
        hand.press(f"button={digit}")
        hand.wait(0.16)
    hand.wait(0.95)
    hand.tell()
    hand.wait(1.2)


def voucher(hand):
    hand.wait(0.3)
    hand.press("voucher-0")
    hand.away()
    hand.wait(1.6)
    hand.tell()
    hand.wait(0.5)
    hand.press("remove")
    hand.away()
    hand.wait(1.2)


def checklist(hand):
    for task in ("Lights", "Count the till"):
        hand.press(f"checkbox={task}")
        hand.wait(0.3)
    hand.away()
    hand.wait(1.3)
    hand.tell()
    hand.wait(0.7)
    for task in ("Lights", "Count the till"):
        hand.press(f"checkbox={task}")
        hand.wait(0.2)
    hand.away()
    hand.wait(1.4)


def brush(hand):
    hand.hold(*hand.on("chart", 0.55, 0.6))
    hand.glide(*hand.on("chart", 0.8, 0.6), 0.9)
    hand.let_go()
    hand.away()
    hand.wait(1.2)
    hand.tell()
    hand.wait(0.8)
    hand.press("clear")
    hand.away()
    hand.wait(1)


def trace(hand):
    # Until the first letter is read.
    hand.wait(2.6)
    hand.begin()
    hand.glide(*hand.on("row-3", 0.25), 0.3)
    hand.wait(0.5)
    hand.tell()
    hand.wait(0.5)
    hand.glide(*hand.on("row-5", 0.25), 0.25)
    hand.wait(0.9)
    # The next one: its values are carried over on slips.
    hand.glide(*hand.on("button=Konstantin"), 0.4)
    hand.press("button=Konstantin")
    hand.wait(3.7)
    hand.glide(*hand.on("row-6", 0.25), 0.4)
    hand.wait(1)
    hand.press("button=Mira Olander")
    hand.away()
    hand.wait(0.3)


def receipts(hand):
    for name in ("Train tickets", "Corner", "Taxi"):
        hand.press(f"checkbox={name}")
        hand.wait(0.2)
    hand.hold(*hand.on("checkbox=Corner"))
    x, y = hand.at[0] / hand.width, hand.at[1] / hand.height
    hand.glide(x + 0.3, y - 0.05, 0.4)
    hand.tell()
    hand.glide(0.84, 0.16, 0.5)
    hand.wait(0.3)
    hand.let_go()
    hand.wait(1)
    hand.press("button=Undo")
    hand.wait(0.8)


def develop(hand):
    hand.wait(1)
    hand.press("button=Headland, closer.jpg")
    hand.away()
    hand.wait(0.7)
    hand.tell()
    hand.wait(2)


def merge_filters(hand):
    names = ("Café", "Mostly", "Under")
    for name in names:
        hand.press(f"button={name}")
        hand.away()
        hand.wait(0.8)
    hand.tell()
    hand.wait(0.5)
    for name in names:
        hand.press(f"button=Remove {name}")
        hand.wait(0.5)
    hand.away()
    hand.wait(0.5)


def ruler(hand):
    hand.press("button=Filter: Up to")
    hand.wait(0.9)
    x, y = hand.on("slider=Highest price", 0.5, 0.35)
    hand.hold(x, y)
    hand.glide(x + 0.25, y, 0.7)
    hand.tell()
    hand.wait(0.3)
    hand.glide(x, y, 0.7)
    hand.let_go()
    hand.wait(0.5)
    hand.press("button=Show")
    hand.away()
    hand.wait(0.8)


def chapters(hand):
    x, y = hand.on("bar", 0.6)
    hand.hold(x, y)
    hand.glide(x, y - 0.2, 0.8)
    hand.tell()
    hand.wait(0.3)
    hand.glide(x, y - 0.6, 0.7)
    hand.let_go()
    hand.wait(0.7)
    hand.press("chapter-3")
    hand.wait(1.1)
    hand.press("bar")
    hand.wait(0.8)
    hand.press("chapter-0")
    hand.move(0.5, 0.3)
    hand.wait(0.7)
    for _ in range(36):
        hand.page.mouse.wheel(0, -20)
        hand.wait(0.016)
    hand.wait(0.6)


def release(hand):
    x, y = hand.on("release")
    hand.hold(x, y)
    hand.glide(x, y - 0.13, 0.8)
    hand.tell()
    hand.wait(0.3)
    hand.glide(x, y - 0.04, 0.6)
    hand.let_go()
    hand.wait(0.8)


def zones(hand):
    x, y = hand.on("hour", 14.5 / 24, 0.2)
    hand.hold(x, y)
    for hour in (11.5, 4.5, 14.5):
        hand.glide(hand.on("hour", hour / 24)[0], y, 0.9)
        hand.wait(0.3)
        if hour == 11.5:
            hand.tell()
    hand.let_go()
    hand.wait(0.3)


def player(hand):
    # Up with the finger, a look at the open player, and down again.
    hand.move(0.4, 0.95)
    hand.drag(0.4, 0.15, 0.8)
    hand.wait(0.7)
    hand.tell()
    hand.wait(0.6)
    hand.move(0.5, 0.2)
    hand.drag(0.5, 0.95, 0.8)
    hand.move(0.4, 0.95)
    hand.wait(0.8)


def fold(hand):
    hand.wait(0.2)
    hand.press("send")
    hand.away()
    hand.wait(1)
    hand.tell()
    hand.wait(2)
    hand.press("another")
    hand.away()
    hand.wait(1)


def shred(hand):
    x, y = hand.on("page")
    hand.hold(x, y)
    hand.glide(x, y + 0.24, 0.7)
    hand.let_go()
    hand.away()
    hand.wait(0.75)
    hand.tell()
    hand.wait(1.3)
    hand.press("button=Put back")
    hand.away()
    hand.wait(1.6)


def peel(hand):
    x, y = hand.on("tab")
    hand.hold(x, y)
    hand.glide(x - 0.3, y - 0.28, 1)
    hand.tell()
    hand.wait(0.2)
    hand.glide(x - 0.5, y - 0.4, 0.4)
    hand.let_go()
    hand.away()
    hand.wait(1.4)
    hand.press("again")
    hand.away()
    hand.wait(1)


def seed_box(hand):
    hand.move(0.45, 0.3)
    hand.wait(0.3)
    hand.hold(0.45, 0.3)
    hand.glide(0.45, 0.334, 0.45)
    hand.tell()
    hand.glide(0.45, 0.5, 0.9)
    hand.let_go()
    hand.wait(0.9)
    hand.tap(0.45, 0.4)
    hand.wait(1.2)
    hand.hold(0.7, 0.4)
    hand.glide(0.25, 0.4, 0.5)
    hand.let_go()
    hand.wait(1.6)
    hand.press("button=Put back")
    hand.wait(0.7)
    hand.press("radio=June")
    hand.wait(0.2)
    hand.hold(0.45, 0.5)
    hand.glide(0.45, 0.3, 0.6)
    hand.let_go()
    hand.wait(1)


def attendance(hand):
    hand.press("button=Ask the")
    hand.wait(1)
    hand.tell()
    hand.wait(0.3)
    hand.press("button=Send to")
    hand.wait(1.5)
    hand.press("button=Undo")
    hand.wait(0.8)
    hand.press("button=Cancel")
    hand.wait(0.7)


def bag(hand):
    for name, way in (("Oak serving tray", "more"), ("Linen throw", "less"), ("Linen throw", "more"), ("Oak serving tray", "less")):
        hand.press(f"button=One {name} {way}")
        hand.wait(1)


def lamp(hand):
    y = 0.5
    hand.hold(*hand.on("lamp", 0.28, y))
    for level in (0.92, 0.06, 0.28):
        hand.glide(*hand.on("lamp", level, y), 1)
        hand.wait(0.3)
        if level == 0.92:
            hand.tell()
    hand.let_go()
    hand.wait(0.3)


def journey(hand):
    for leg in ("Rail to Lyon", "Rail to Lyon", "Road to Annecy", "Road to Annecy"):
        hand.press(f"button={leg}")
        hand.away()
        hand.wait(0.8)
        if hand.told is None:
            hand.tell()


def seats(hand):
    plan = "slider=Seats"
    hand.hold(*hand.on(plan, 0.5, 0.6))
    hand.wait(0.4)
    hand.begin()
    # Left and near, right and far, and back.
    slide = lambda t: hand.on(plan, 0.5 - 0.4 * math.sin(t * math.tau), 0.6 + 0.28 * math.sin(2 * t * math.tau))
    hand.path(1.8, lambda t: slide(0.4 * t))
    hand.tell()
    hand.path(2.7, lambda t: slide(0.4 + 0.6 * t))


def sign(hand):
    hand.press("action")
    hand.wait(0.8)
    x, y = hand.on("pad", 0.15, 0.6)
    hand.hold(x, y)
    hand.path(1.3, lambda t: (x + 0.55 * t, y - 0.045 * math.sin(t * 15) * (1 - 0.7 * t)))
    hand.let_go()
    hand.wait(0.2)
    hand.tell()
    hand.wait(0.3)
    hand.press("finish")
    hand.wait(1.4)
    hand.press("button=Undo")
    hand.wait(0.9)


def search(hand):
    hand.page.mouse.click(0.885 * hand.width, hand.height - 50)
    hand.wait(0.6)
    for letter in "len":
        hand.page.keyboard.type(letter)
        hand.wait(0.15)
    hand.wait(0.4)
    hand.tell()
    hand.wait(0.8)
    hand.press("button=Back to")
    hand.wait(1)


def ticket(hand):
    hand.press("wallet")
    hand.away()
    hand.wait(1.1)
    hand.tell()
    hand.wait(0.7)
    hand.press("wallet")
    hand.away()
    hand.wait(1)


def dictate(hand):
    hand.press("button=Dictate")
    hand.away()
    hand.wait(4)
    hand.tell()
    hand.wait(3)


def speak(hand):
    hand.press("button=Speak")
    hand.away()
    hand.wait(1.3)
    hand.tell()
    hand.wait(5)


def day(hand):
    x, y = hand.on("hours", 0.1)
    hand.hold(x, y)
    for at in (0.55, 0.95, 0.1):
        hand.glide(hand.on("hours", at)[0], y, 1.4)
        if at == 0.55:
            hand.tell()
    hand.let_go()
    hand.wait(0.3)


def zip_up(hand):
    hand.press("button=Zip")
    hand.away()
    hand.wait(1.4)
    hand.tell()
    hand.wait(3)


def deck(hand):
    x, y = hand.on("card-0")
    for way in (-0.55, -0.55):
        hand.move(x, y)
        hand.page.mouse.down()
        hand.glide(x + way * 0.6, y - 0.02, 0.4)
        if hand.told is None:
            hand.tell()
        hand.glide(x + way, y - 0.03, 0.15)
        hand.let_go()
        hand.wait(0.8)
    for _ in range(2):
        hand.press("button=Previous place")
        hand.wait(0.7)


def level(hand):
    x, y = hand.on("dial")
    hand.hold(x, y)
    hand.glide(x + 0.17, y, 1)
    hand.tell()
    hand.wait(0.2)
    hand.glide(x, y, 1)
    hand.let_go()
    hand.wait(0.7)


def repair(hand):
    hand.wait(2.5)
    hand.tell()
    hand.wait(0.8)
    hand.press("allow")
    hand.away()
    hand.wait(4)


def find(hand):
    hand.press("button=Find")
    hand.wait(0.4)
    for letter in "rent":
        hand.page.keyboard.type(letter)
        hand.wait(0.12)
    hand.wait(0.4)
    hand.press("button=Next match")
    hand.wait(0.5)
    hand.tell()
    hand.wait(0.3)
    hand.press("button=Next match")
    hand.wait(0.7)
    hand.press("button=Close search")
    hand.away()
    hand.wait(1)


def stickers(hand):
    for sticker, x, y in ((3, 0.3, 0.5), (6, 0.6, 0.52)):
        hand.hold(*hand.on(f"sticker-{sticker}"))
        if sticker == 6:
            x0, y0 = hand.on("sticker-6")
            hand.glide(x0, y0 - 0.055, 0.5)
            hand.tell()
        hand.glide(x + 0.1, y + 0.08, 0.8)
        hand.glide(x, y, 0.4)
        hand.let_go()
        hand.wait(0.6)
    for _ in range(2):
        hand.press("undo")
        hand.wait(0.6)


def versions(hand):
    line = "slider=Versions"
    hand.hold(*hand.on(line, 0.97))
    for at in (0.55, 0.3, 0.97):
        hand.glide(*hand.on(line, at), 1.2)
        hand.wait(0.3)
        if hand.told is None:
            hand.tell()
    hand.let_go()
    hand.wait(0.4)


def week(hand):
    hand.hold(*hand.on("button=Walk outside, Sunday"))
    hand.wait(0.8)
    hand.let_go()
    hand.wait(0.7)
    hand.tell()
    hand.wait(0.5)
    hand.press("button=Undo")
    hand.away()
    hand.wait(0.8)


def sidebar(hand):
    hand.wait(0.3)
    x, y = hand.on("slider=Width of the list")
    hand.hold(x, y)
    for to in (0.13, 0.47, x):
        hand.glide(to, y, 0.9)
        hand.wait(0.3)
        if hand.told is None:
            hand.tell()
    hand.let_go()
    hand.wait(0.4)


def hold_delete(hand):
    hand.hold(*hand.on("hold"))
    hand.wait(0.8)
    hand.tell()
    hand.wait(0.7)
    hand.let_go()
    hand.away()
    hand.wait(1.2)
    hand.press("undo")
    hand.away()
    hand.wait(0.9)


def cut(hand):
    hand.hold(*hand.on("words", 0.24, 0.16))
    hand.glide(*hand.on("words", 0.72, 0.16), 1)
    hand.tell()
    hand.wait(0.3)
    hand.let_go()
    hand.away()
    hand.wait(1.3)
    hand.press("undo")
    hand.away()
    hand.wait(1.2)


def file_paper(hand):
    hand.hold(*hand.on("button=Water bill"))
    hand.glide(*hand.on("button=Home"), 0.7)
    hand.wait(1.3)
    hand.tell()
    hand.wait(0.3)
    hand.let_go()
    hand.away()
    hand.wait(1)
    hand.press("button=Undo")
    hand.away()
    hand.wait(1)


def press_down(hand):
    x, y = hand.on("block", 0.5, 0.35)
    hand.hold(x, y)
    hand.glide(x, y + 0.13, 1)
    hand.tell()
    hand.wait(0.3)
    hand.glide(x, y, 0.8)
    hand.let_go()
    hand.wait(0.6)


def share(hand):
    for line, person in (("Garlic bread", "A"), ("Sea bass", "J"), ("House red", "M")):
        hand.hold(*hand.on(f"button={line}", 0.4))
        hand.glide(*hand.on(f"button={person},"), 0.7)
        if person == "J":
            hand.tell()
        hand.let_go()
        hand.wait(0.4)
    for _ in range(3):
        hand.press("button=Undo")
        hand.wait(0.35)
    hand.wait(0.3)


def rename(hand):
    field = hand.find("textbox=Name")
    field.click()
    hand.begin()
    hand.tell()
    hand.wait(0.5)
    for name in ("Paper Newt", "Fig & Gantry"):
        hand.page.keyboard.press("ControlOrMeta+a")
        for letter in name:
            hand.page.keyboard.type(letter)
            hand.wait(0.09)
        hand.wait(0.9)


def water(hand):
    hand.hold(*hand.on("button=Spider plant", 0.5, 0.6))
    hand.wait(1.7)
    hand.let_go()
    hand.away()
    hand.wait(0.6)
    hand.tell()
    hand.wait(0.6)
    hand.press("button=Undo")
    hand.away()
    hand.wait(1.2)


def paint(hand):
    seam = "slider=Where the two paints meet"
    x, y = hand.on(seam)
    hand.hold(x, y)
    hand.glide(x - 0.09, y, 0.7)
    hand.glide(x + 0.05, y, 0.8)
    hand.glide(x, y, 0.5)
    hand.let_go()
    hand.wait(0.3)
    hand.tell()
    hour = "slider=Time of day"
    x, y = hand.on(hour, 0.69)
    hand.hold(x, y)
    for at in (0.98, 0.15, 0.69):
        hand.glide(*hand.on(hour, at), 0.9)
        hand.wait(0.2)
    hand.let_go()
    hand.wait(0.3)


def stay(hand):
    x, y = hand.on("slider=Leave")
    hand.hold(x, y)
    day = 60 / hand.width
    hand.glide(x + 2 * day, y, 0.7)
    hand.tell()
    hand.wait(0.3)
    hand.glide(x - day, y, 0.9)
    hand.wait(0.2)
    hand.glide(x, y, 0.4)
    hand.let_go()
    hand.wait(0.5)


def cook(hand):
    for _ in range(2):
        hand.press("button=One guest more")
        hand.wait(0.7)
    hand.tell()
    hand.wait(0.4)
    hand.press("button=Next step")
    hand.wait(1.3)
    hand.move(0.5, 0.3)
    hand.drag(0.5, 0.8, 0.4)
    hand.wait(0.9)
    for _ in range(2):
        hand.press("button=One guest fewer")
        hand.wait(0.5)


def night(hand):
    x, y = hand.on("slider=Asleep")
    hand.hold(x, y)
    hand.glide(x + 0.18, y, 1)
    hand.wait(0.2)
    hand.glide(x - 0.06, y, 1)
    hand.tell()
    hand.wait(0.2)
    hand.glide(x, y, 0.5)
    hand.let_go()
    hand.wait(0.4)


def steep(hand):
    hand.press("button=Put the leaves")
    hand.away()
    hand.wait(4)
    hand.tell()
    hand.wait(2)


def straighten(hand):
    x, y = hand.on("button=Bottom right corner")
    hand.hold(x, y)
    hand.glide(x + 0.075, y + 0.055, 0.9)
    hand.tell()
    hand.wait(0.3)
    hand.let_go()
    hand.wait(0.3)
    hand.press("button=Straighten")
    hand.away()
    hand.wait(1.8)


def leaf(hand):
    x, y = hand.on("hand", 0.88, 0.8)
    back = hand.on("hand", 0.12, 0.8)[0]
    hand.hold(x, y)
    hand.glide(0.56, y - 0.08, 1)
    hand.tell()
    hand.wait(0.3)
    hand.glide(back, y, 0.8)
    hand.let_go()
    hand.wait(0.9)
    hand.hold(back, y)
    hand.glide(x, y, 1.2)
    hand.let_go()
    hand.away()
    hand.wait(0.9)


def replan(hand):
    x, y = hand.on("grip-berta")
    hand.hold(x, y)
    hand.glide(x, hand.on("grip-lift")[1], 1.2)
    hand.tell()
    hand.wait(0.5)
    hand.glide(x, y, 1)
    hand.let_go()
    hand.away()
    hand.wait(0.8)


def board(hand):
    x, y = hand.on("button=Dahlias", 0.5, 0.3)
    hand.hold(x, y)
    hand.glide(*hand.on("button=Daisies", 0.4, 0.1), 0.9)
    hand.tell()
    hand.wait(0.4)
    hand.glide(*hand.on("button=Yellow daisies", 0.5, 0.5), 0.7)
    hand.wait(0.3)
    hand.glide(x, y, 0.9)
    hand.let_go()
    hand.away()
    hand.wait(0.8)


def travel(hand):
    line = hand.find("line").bounding_box()
    x = 0.12
    at = lambda f: (line["y"] + line["height"] * f) / (line["y"] + line["height"] + 14)
    hand.hold(x, at(0.28))
    hand.glide(x, at(0.6), 1.3)
    hand.tell()
    hand.glide(x, at(0.97), 1.5)
    hand.wait(0.3)
    hand.glide(x, at(0.28), 1.6)
    hand.let_go()
    hand.wait(0.3)


def label(hand):
    hand.press("word")
    hand.page.keyboard.press("ControlOrMeta+a")
    for letter in "Red lentils":
        hand.page.keyboard.type(letter)
        hand.wait(0.08)
    hand.wait(0.3)
    hand.tell()
    hand.wait(0.5)
    hand.press("stick")
    hand.away()
    hand.wait(1.4)
    hand.wait(0.8)
    hand.press("undo")
    hand.away()
    hand.wait(1)


def notices(hand):
    hand.press("button=Orla, 3")
    hand.away()
    hand.wait(0.9)
    x, y = hand.on("notice-1", 0.7)
    hand.hold(x, y)
    hand.glide(x - 0.3, y, 0.5)
    hand.tell()
    hand.glide(x - 0.6, y, 0.3)
    hand.let_go()
    hand.wait(0.9)
    hand.press("button=Undo")
    hand.wait(0.8)
    hand.press("pile-orla")
    hand.away()
    hand.wait(0.9)


def fill_case(hand):
    things = ("Jumper", "Shoes", "Rain coat", "Book")
    for thing in things:
        hand.tap(*hand.on(f"button={thing}, not packed", 0.5, 0.4))
        hand.wait(0.45)
    hand.away()
    hand.wait(0.4)
    hand.tell()
    hand.wait(0.6)
    for thing in reversed(things):
        hand.tap(*hand.on(f"button={thing}, packed", 0.5, 0.4))
        hand.wait(0.3)
    hand.away()
    hand.wait(0.8)


def closer(hand):
    for level in ("Months", "Days", "Months", "Years"):
        hand.press(f"button={level}")
        hand.wait(1.2)
        if level == "Days":
            hand.tell()


def stroke(hand):
    hand.hold(*hand.on("letter", 0.24, 0.14))
    hand.glide(*hand.on("letter", 0.7, 0.14), 0.8)
    hand.tell()
    hand.wait(0.2)
    hand.let_go()
    hand.wait(0.8)
    hand.press("other")
    hand.away()
    hand.wait(0.9)


# What to do with each effect while it is recorded. A scene ends as it began
# where the effect can; otherwise its end dissolves into its beginning.
SCENES = {
    "agent-questions": request,
    "bedtime": night,
    "board-columns": board,
    "card-detail": card_page,
    "card-pack": pack,
    "code-verify": code,
    "coupon-apply": voucher,
    "crop-straighten": level,
    "day-plan": replan,
    "done-tasks": checklist,
    "drag-filter": brush,
    "drag-sidebar": sidebar,
    "field-trace": trace,
    "file-rows": receipts,
    "film-upload": develop,
    "filter-pill": merge_filters,
    "filter-sheet": ruler,
    "folder-drop": file_paper,
    "glass-contents": chapters,
    "habit-week": week,
    "hold-to-delete": hold_delete,
    "image-press": press_down,
    "incident-timeline": repair,
    "label-maker": label,
    "drag-to-release": release,
    "luggage": fill_case,
    "meeting-zones": zones,
    "mini-player": player,
    "name-it": rename,
    "notice-stack": notices,
    "paint-wall": paint,
    "paper-plane": fold,
    "peel-stickers": stickers,
    "photo-book": leaf,
    "photo-shredder": shred,
    "photo-years": closer,
    "plant-care": water,
    "protective-film": peel,
    "recipe-steps": cook,
    "seed-box": seed_box,
    "reminder-sheet": attendance,
    "rolling-numbers": bag,
    "room-light": lamp,
    "route-timeline": journey,
    "scan-page": straighten,
    "seat-picker": seats,
    "sign-agreement": sign,
    "split-bill": share,
    "stay-dates": stay,
    "suggested-edits": stroke,
    "swipe-cards": deck,
    "tab-search": search,
    "tea-timer": steep,
    "ticket-wallet": ticket,
    "toolbar-search": find,
    "train-window": travel,
    "transcript-cut": cut,
    "version-scrub": versions,
    "voice-input": dictate,
    "voice-matrix": speak,
    "weather-scrubber": day,
    "zip-files": zip_up,
}


def effects():
    """The effects, and the most bytes each kind of file may take."""
    code = (
        "import { EFFECTS, MEDIA_BUDGET, TILE_WIDTH } from './src/lib/effects.ts';"
        "console.log(JSON.stringify([EFFECTS.map((e) => ({ ...e, ratio: e.height / TILE_WIDTH })), MEDIA_BUDGET]))"
    )
    return json.loads(subprocess.check_output(["bun", "-e", code], cwd=WEBSITE))


def serve(directory):
    class Quiet(http.server.SimpleHTTPRequestHandler):
        def log_message(self, *args):
            pass

    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), functools.partial(Quiet, directory=str(directory)))
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return f"http://127.0.0.1:{server.server_port}"


def within(budget, path, qualities, encode):
    """Writes `path` with the first of `qualities`, best first, that fits."""
    for quality in qualities:
        encode(quality)
        if path.stat().st_size <= budget[path.suffix]:
            return quality
    size = path.stat().st_size
    path.unlink()
    raise RuntimeError(f"{path.name}: {size} bytes at the lowest quality, at most {budget[path.suffix]}: make its scene shorter or calmer")


def width_of(effect):
    return WIDER.get(effect["id"], POINTS[effect["stage"]])


def open_demo(browser, origin, effect, height):
    page = browser.new_page(viewport={"width": width_of(effect), "height": height}, device_scale_factor=2)
    errors = []
    page.on("pageerror", lambda error: errors.append(str(error)))
    page.set_default_timeout(8000)
    page.goto(f"{origin}/play/index.html?theme=dark&idiom={'phone' if effect['stage'] == 'phone' else 'desktop'}#{effect['demo']}")
    page.wait_for_function("document.getElementById('status').style.display === 'none' && document.querySelector('#app .nsh-v')")
    page.wait_for_timeout(1500)
    return page, errors


def picture_stage(browser, origin, effect, out, budget):
    page, errors = open_demo(browser, origin, effect, PHONE_HEIGHT)
    screen = Image.open(io.BytesIO(page.screenshot())).convert("RGB")
    page.close()
    if errors:
        raise RuntimeError(f"{effect['id']}: {errors[0]}")
    path = out / f"{effect['id']}-stage.webp"
    quality = within(budget, path, range(82, 29, -4), lambda quality: screen.save(path, quality=quality, method=6))
    print(f"{effect['id']}: stage {path.stat().st_size / 1000:.0f} kB (quality {quality})")


def dissolve(folder, last, first):
    """A short dissolve between two frames that differ, as (file, seconds)."""
    a, b = (Image.open(folder / name).convert("RGB") for name in (last, first))
    b = b.resize(a.size)
    if max(ImageStat.Stat(ImageChops.difference(a, b)).mean) < 1:
        return []
    steps = 10
    for step in range(1, steps):
        Image.blend(a, b, step / steps).save(folder / f"seam{step}.jpg", quality=95)
    return [(f"seam{step}.jpg", 1 / FPS) for step in range(1, steps)]


def record(browser, origin, effect, out, budget):
    points = width_of(effect)
    height = round(points * effect["ratio"])
    page, errors = open_demo(browser, origin, effect, height)
    hand = Hand(page, points, height)
    frames = []
    cdp = page.context.new_cdp_session(page)

    def frame(event):
        frames.append((event["metadata"]["timestamp"], event["data"]))
        cdp.send("Page.screencastFrameAck", {"sessionId": event["sessionId"]})

    with tempfile.TemporaryDirectory() as folder:
        folder = pathlib.Path(folder)
        # The still view first: Chrome sends a frame only when something changes.
        page.screenshot(path=folder / "first.jpg", type="jpeg", quality=95)
        cdp.on("Page.screencastFrame", frame)
        start = time.time()
        cdp.send("Page.startScreencast", {"format": "jpeg", "quality": 95, "maxWidth": points * 2, "maxHeight": height * 2})
        SCENES.get(effect["id"], sway)(hand)
        end = time.time()
        cdp.remove_listener("Page.screencastFrame", frame)
        cdp.send("Page.stopScreencast")
        page.close()
        if errors:
            raise RuntimeError(f"{effect['id']}: {errors[0]}")

        # Chrome's frames come at uneven times: each is shown until the next.
        size = f"{PIXELS}:{round(PIXELS * effect['ratio'] / 2) * 2}"
        shown = [(start, "first.jpg")]
        for i, (at, data) in enumerate(frames):
            (folder / f"{i}.jpg").write_bytes(base64.b64decode(data))
            shown.append((max(at, start), f"{i}.jpg"))
        begin = hand.begun or start
        told = hand.told or begin

        def part(since, until):
            """What is on the screen between two moments, as (file, seconds)."""
            for (at, file), (after, _) in zip(shown, shown[1:] + [(end, "")]):
                if (seconds := min(after, until) - max(at, since)) > 0:
                    yield file, seconds

        # From the telling moment to the end, then on from the beginning.
        after, before = [*part(told, end)], [*part(begin, told)]
        seam = dissolve(folder, after[-1][0], before[0][0]) if after and before else []
        lines = [line for file, seconds in [*after, *seam, *before] for line in (f"file '{file}'", f"duration {seconds:.4f}")]
        (folder / "frames.txt").write_text("\n".join(lines))
        video = out / f"{effect['id']}.mp4"
        crf = within(budget, video, range(27, 37), lambda crf: subprocess.run(
            ["ffmpeg", "-y", "-loglevel", "error", "-f", "concat", "-i", folder / "frames.txt",
             "-vf", f"fps={FPS},scale={size}:flags=lanczos:out_color_matrix=bt709:out_range=tv,format=yuv420p", "-an",
             "-c:v", "libx264", "-preset", "veryslow", "-crf", str(crf),
             # Named as sRGB: a loop without it plays lighter than its still.
             "-bsf:v", "h264_metadata=colour_primaries=1:transfer_characteristics=13:matrix_coefficients=1",
             "-movflags", "+faststart", video],
            check=True,
        ))
        # The still is the loop's own first frame, so starting the loop changes nothing.
        subprocess.run(["ffmpeg", "-y", "-loglevel", "error", "-i", video, "-frames:v", "1", folder / "still.png"], check=True)
        still = out / f"{effect['id']}.webp"
        first = Image.open(folder / "still.png").convert("RGB")
        quality = within(budget, still, range(82, 49, -4), lambda quality: first.save(still, quality=quality, method=6))
    print(f"{effect['id']}: {end - begin:.1f} s, {len(frames)} frames, loop {video.stat().st_size / 1000:.0f} kB (crf {crf}), still {still.stat().st_size / 1000:.0f} kB (quality {quality})")


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("ids", nargs="*", help="effects to record (default: all that are built)")
    parser.add_argument("--public", type=pathlib.Path, default=WEBSITE / "public")
    parser.add_argument("--out", type=pathlib.Path)
    args = parser.parse_args()
    out = args.out or args.public / "effects"
    known, budget = effects()
    if unknown := set(args.ids) - {effect["id"] for effect in known}:
        sys.exit(f"unknown effects: {', '.join(sorted(unknown))}")
    chosen = [effect for effect in known if not args.ids or effect["id"] in args.ids]
    built = [effect for effect in chosen if (args.public / "play/demos" / f"{effect['demo']}.js").exists()]
    for effect in chosen:
        if effect not in built:
            print(f"{effect['id']}: its demo is not built, skipped")
    out.mkdir(parents=True, exist_ok=True)
    origin = serve(args.public)
    with sync_playwright() as playwright:
        browser = playwright.chromium.launch(channel="chrome", args=["--use-angle=metal"] if sys.platform == "darwin" else [])
        failed = []
        for effect in built:
            try:
                record(browser, origin, effect, out, budget)
                if effect["stage"] == "phone":
                    picture_stage(browser, origin, effect, out, budget)
            except Exception as error:
                failed.append(effect["id"])
                print(f"{effect['id']}: {str(error).splitlines()[0]}", file=sys.stderr)
        browser.close()
    if failed:
        sys.exit(f"not recorded: {', '.join(failed)}")


if __name__ == "__main__":
    main()
