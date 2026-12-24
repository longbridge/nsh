// Inspired by Coupon that turns into dust by Mehran (@AetherMaker): https://kitesmotion.com/a/coupon-that-turns-into-dust-078451
//
// A voucher that becomes a line of the bill. Vouchers hang under the bill as
// luggage tags: tap one and it moves up into the bill, small, next to what it
// takes off, while the total rolls to the new price. Taking it off brings it
// back to its place, and tapping another swaps the two.
//
// Each tag has one animated value, 0 in its place and 1 in the bill, and every
// change only gives a spring a new target. A spring turns around with the
// speed it has, so nothing has to be waited for: any tap counts, at any time.
//
// What to take: `createVouchers` with `VoucherLine`, which is the tags, the way
// they go and the field for a code, and `RollingTotal`, whose digits turn to the
// next amount. The trip and its prices are only around them.

import {
  type AnimatedValue,
  announce,
  Canvas,
  type CanvasRenderingContext2D,
  createAnimatedValue,
  effect,
  keymap,
  mount,
  Path2D,
  reduceMotion,
  Scroll,
  setColorScheme,
  signal,
  Text,
  type TextStyle,
  View,
  type ViewRef,
  windowSize,
} from "nsh";
import { Button, Input, Switch } from "nsh/base";

const INK = "#0b1614";
const CARD = "#142321";
const LINE = "#23342f";
const TEXT = "#f1ede2";
const SOFT = "#a3b3ad";
const PAPER = "#f0a868";
const PAPER_INK = "#2c1605";
const UNUSED = "#1f302c";

/** The tags' size, the small one in the bill, and where both are in the voucher area. */
const TAG = { width: 80, height: 108, top: 72 };
const SMALL = { scale: 0.36, left: 16, top: 6 };

interface Voucher {
  code: string;
  percent: number;
  /** The least amount it can be used on. */
  from?: number;
  /** The day it ended. */
  ended?: string;
  /** Not on show until its code is entered; these come last. */
  hidden?: boolean;
}
const money = (value: number) => `$${value.toFixed(2)}`;

/** A spring without bounce: `rate` sets how soon it settles (about 6.6 / rate seconds). */
const glide = (value: AnimatedValue, to: number, rate = 15) => {
  if (!reduceMotion()) return value.spring(to, { stiffness: rate * rate, damping: 2 * rate });
  value.set(to);
  return Promise.resolve({ finished: true });
};
const fade = (value: AnimatedValue, to: number, duration: number, delay = 0) => value.timing(to, { duration, delay, easing: "easeOut" });

/** A luggage tag: two cut corners at the top and a hole for the string. */
const drawTag = (paper: string) => (cx: CanvasRenderingContext2D, { width: w, height: h }: { width: number; height: number }) => {
  const cut = 16;
  const r = 9;
  cx.beginPath();
  cx.moveTo(cut, 0);
  cx.lineTo(w - cut, 0);
  cx.lineTo(w, cut);
  cx.lineTo(w, h - r);
  cx.arcTo(w, h, w - r, h, r);
  cx.lineTo(r, h);
  cx.arcTo(0, h, 0, h - r, r);
  cx.lineTo(0, cut);
  cx.closePath();
  cx.fillStyle = paper;
  cx.fill();
  cx.beginPath();
  cx.arc(w / 2, 14, 5, 0, Math.PI * 2);
  cx.fillStyle = INK;
  cx.fill();
};
const USABLE = drawTag(PAPER);
const UNUSABLE = drawTag(UNUSED);

const RING = "focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-[#f1ede2]";
const LINK = `rounded-md transition-colors duration-100 hover:bg-white/8 active:bg-white/14 ${RING}`;

// The total. Every place of it is a slot that stays: a digit's slot is a strip of
// 0 to 9 on a spring of its own, which turns the way the amount went, and a digit
// that did not change does not move. Screen readers get the amount as one text.

/** A digit of a place (10 to the `place`), or a fixed character. */
interface Slot {
  key: string;
  char?: string;
  place?: number;
}
// From left to right, the only order they ever have.
const SLOTS: Slot[] = [
  { key: "$", char: "$" },
  { key: "3", place: 3 },
  { key: "2", place: 2 },
  { key: "1", place: 1 },
  { key: "0", place: 0 },
  { key: "point", char: "." },
  { key: "-1", place: -1 },
  { key: "-2", place: -2 },
];
const FACE: TextStyle = { fontWeight: "600", fontVariant: ["tabular-nums"], color: TEXT };

/** Line icons in a box of 20 points. */
const ICONS = {
  close: "M5.5 5.5 14.5 14.5M14.5 5.5 5.5 14.5",
  plus: "M10 4V16M4 10H16",
  minus: "M4 10H16",
  check: "M4.5 10.5 8.5 14 15.5 6",
};
type IconName = keyof typeof ICONS;

function Icon(props: { name: IconName; size: number; tint: string }) {
  return (
    <Canvas
      style={{ pointerEvents: "none", width: props.size, height: props.size }}
      draw={(cx, { width }) => {
        cx.scale(width / 20, width / 20);
        cx.strokeStyle = props.tint;
        cx.lineWidth = 1.6;
        cx.lineCap = cx.lineJoin = "round";
        cx.stroke(new Path2D(ICONS[props.name]));
      }}
    />
  );
}

function RollingTotal(props: { amount: number; size: number; line: number }) {
  const { size, line } = props;
  // The width of each character, measured once.
  const chars = ["0", "$", "."];
  const widths = signal<Record<string, number>>({});
  const slots = SLOTS.map((slot) => ({
    ...slot,
    x: createAnimatedValue(0),
    seen: createAnimatedValue(0),
    // The strip's place: it only grows as digits roll up, and shows modulo 10.
    roll: createAnimatedValue(0),
    at: 0,
    on: false,
  }));
  let last: number | undefined;

  effect(() => {
    if (!chars.every((char) => widths()[char])) return;
    const cents = Math.round(props.amount * 100);
    const digits = String(cents).padStart(3, "0");
    const still = last === undefined || reduceMotion();
    const up = last === undefined || cents >= last;
    last = cents;
    const move = (value: AnimatedValue, to: number, slower = 0) => {
      if (still) return value.set(to);
      const k = 520 / (1 + slower * 0.12);
      value.spring(to, { stiffness: k, damping: 2 * Math.sqrt(k) });
    };
    let x = 0;
    for (const slot of slots) {
      const shown = slot.place === undefined || slot.place + 3 <= digits.length;
      if (shown && !slot.on) {
        // It comes in at the number's start.
        slot.x.set(x);
        slot.at = 0;
        slot.roll.set(0);
      }
      if (slot.place !== undefined) {
        const now = ((slot.at % 10) + 10) % 10;
        const to = shown ? Number(digits[digits.length - 3 - slot.place]) : 0;
        slot.at += up ? (to - now + 10) % 10 : -((now - to + 10) % 10);
        // The higher the place, the slower it settles.
        move(slot.roll, slot.at, slot.place + 2);
      }
      move(slot.x, x);
      move(slot.seen, shown ? 1 : 0);
      slot.on = shown;
      if (shown) x += widths()[slot.char ?? "0"];
    }
  });

  return (
    <View
      accessibilityElementsHidden
      importantForAccessibility="no-hide-descendants"
      style={{
        height: line,
        overflow: "hidden",
        pointerEvents: "none",
        maskImage: "linear-gradient(180deg, transparent 0%, black 17%, black 83%, transparent 100%)",
      }}
    >
      <Each of={chars}>
        {(char) => (
          <Text
            onLayout={({ bounds }) => widths.set({ ...widths(), [char()]: bounds.size.width })}
            style={{ ...FACE, position: "absolute", left: 0, top: 0, opacity: 0, fontSize: size }}
          >
            {char()}
          </Text>
        )}
      </Each>
      <Each of={slots}>
        {(item) => {
          const slot = item();
          const strip = slot.char ? [slot.char] : ["0", "1", "2", "3", "4", "5", "6", "7", "8", "9", "0"];
          return (
            <View
              style={{
                position: "absolute",
                left: 0,
                top: 0,
                width: size,
                opacity: slot.seen,
                translate: [slot.x, slot.char ? 0 : slot.roll.mod(10).mul(-line)],
              }}
            >
              <Each of={strip}>{(char) => <Text style={{ ...FACE, fontSize: size, lineHeight: line, height: line }}>{char()}</Text>}</Each>
            </View>
          );
        }}
      </Each>
    </View>
  );
}

/** The vouchers for a bill of `amount`: which is in use, and the ways of the tags. `width` is the bill's. */
function createVouchers(vouchers: Voucher[], amount: () => number, width: () => number, onChange: () => void) {
  /** Four tags are as wide as the bill; more of them, or a narrow window, scroll. */
  const pitch = () => Math.max(TAG.width + 10, (width() - TAG.width) / 3);

  const used = signal(-1);
  /** The one the bill's line speaks of, also while it fades. */
  const latest = signal(0);
  const typing = signal(false);
  const code = signal("");
  const found = signal(false);
  const said = signal("");

  const saving = (i: number) => (i < 0 ? 0 : (amount() * vouchers[i].percent) / 100);
  const missing = (i: number) => Math.max(0, (vouchers[i].from ?? 0) - amount());
  const usable = (i: number) => !vouchers[i].ended && missing(i) === 0;
  const shown = () => vouchers.map((_, i) => i).filter((i) => found() || !vouchers[i].hidden);

  // Per tag: how far it is on its way, how much of the moving one and of the
  // one in the row is seen, and where its place in the row is now.
  const at = vouchers.map(() => createAnimatedValue(0));
  const moving = vouchers.map(() => createAnimatedValue(0));
  const resting = vouchers.map(() => createAnimatedValue(1));
  const place = vouchers.map((_, i) => signal(i * pitch()));
  const away = vouchers.map(() => false);
  let scrolled = 0;

  const line = createAnimatedValue(0);
  const empty = createAnimatedValue(1);
  const row = createAnimatedValue(1);
  const field = createAnimatedValue(0);

  const tags: (ViewRef | undefined)[] = [];
  let codeButton: ViewRef | undefined;
  /** The control that was pressed is gone: the focus goes to the one that took its place. */
  const focus = (to: () => ViewRef | undefined) => void setTimeout(() => to()?.focus(), 0);

  /** The bill's line: what the voucher in use takes off, once its tag is there, or empty. */
  const showLine = async () => {
    const i = used();
    if (i >= 0) fade(empty, 0, 70);
    await fade(line, 0, 60);
    if (used() !== i) return;
    if (i < 0) return void fade(empty, 1, 160, 120);
    latest.set(i);
    fade(line, 1, 180, 140);
  };

  const goHome = async (i: number) => {
    place[i].set(i * pitch() - scrolled);
    const { finished } = await glide(at[i], 0);
    if (!finished || used() === i) return;
    away[i] = false;
    moving[i].set(0);
    resting[i].set(1);
  };
  /** Another takes its place in the bill: it fades there and is back in the row, so the two never cross. */
  const giveWay = async (i: number) => {
    const { finished } = await fade(moving[i], 0, 100);
    if (!finished || used() === i) return;
    away[i] = false;
    at[i].set(0);
    fade(resting[i], 1, 160);
  };

  const type = (on: boolean) => {
    typing.set(on);
    code.set("");
    const secret = vouchers.find((voucher) => voucher.hidden);
    said.set(on && secret ? `Try ${secret.code}` : "");
    fade(field, on ? 1 : 0, on ? 160 : 90, on ? 60 : 0);
    fade(row, on ? 0 : 1, on ? 90 : 160, on ? 0 : 60);
  };
  const remove = () => {
    const i = used();
    if (i < 0) return;
    used.set(-1);
    onChange();
    said.set("");
    goHome(i);
    showLine();
  };
  const use = (i: number) => {
    const { code, ended } = vouchers[i];
    if (used() === i) return remove();
    if (ended) return said.set(`${code} ended on ${ended}`);
    if (missing(i) > 0) return said.set(`Add ${money(missing(i))} more to use ${code}`);
    const before = used();
    if (!away[i]) place[i].set(typing() ? 0 : i * pitch() - scrolled);
    away[i] = true;
    used.set(i);
    onChange();
    said.set("");
    if (typing()) type(false);
    resting[i].set(0);
    moving[i].set(1);
    glide(at[i], 1);
    if (before >= 0) giveWay(before);
    showLine();
  };
  const enter = () => {
    const entered = code().trim().toUpperCase();
    if (!entered) return;
    const i = vouchers.findIndex((voucher) => voucher.code === entered);
    if (i < 0) return said.set(`There is no voucher ${entered}`);
    if (vouchers[i].hidden) found.set(true);
    if (i === used()) type(false);
    else use(i);
    if (!typing()) focus(() => tags[i]);
  };
  /** After the amount has changed: the voucher in use may need more than is left. */
  const check = () => {
    const i = used();
    if (i < 0 || missing(i) === 0) return;
    remove();
    said.set(`${vouchers[i].code} is off: it needs $${vouchers[i].from}`);
  };
  // Escape closes the field, from inside the field too.
  effect(() => {
    if (!typing()) return;
    return keymap.bind(
      "escape",
      () => {
        type(false);
        focus(() => codeButton);
      },
      { when: "always" },
    );
  });

  const terms = (i: number) => {
    const { ended, from } = vouchers[i];
    return ended ? `Ended ${ended}` : from ? `From $${from}` : "Any trip";
  };

  return {
    list: vouchers, used, latest, saving, line, check,
    // For the tags and the field.
    pitch, typing, code, said, usable, shown, at, moving, resting, place, empty, row, field, tags, focus, type, remove, use, enter, terms,
    scroll: (x: number) => (scrolled = x),
    codeRef: (view: ViewRef | undefined) => (codeButton = view),
  };
}
type Vouchers = ReturnType<typeof createVouchers>;

/** A tag on its way, or small in the bill. */
function MovingTag(props: { vouchers: Vouchers; i: number }) {
  const { i } = props;
  const { list, at, moving, place } = props.vouchers;
  const steps = Array.from({ length: 25 }, (_, k) => k / 24);
  const size = (t: number) => 1 - (1 - SMALL.scale) * Math.min(1, t * 1.5);
  // Up into the bill's line first, then along it: over no other tag's text.
  const x = (t: number) => (SMALL.left - place[i]()) * t * t * (3 - 2 * t) - (TAG.width * (1 - size(t))) / 2;
  const y = (t: number) => (SMALL.top - TAG.top) * (1 - (1 - t) ** 4) - (TAG.height * (1 - size(t))) / 2;
  const along = (output: (t: number) => number) =>
    at[i].interpolate({ inputRange: steps, outputRange: steps.map(output), extrapolate: "clamp" });
  return (
    <View
      style={{
        position: "absolute",
        left: place[i](),
        top: TAG.top,
        width: TAG.width,
        height: TAG.height,
        opacity: moving[i],
        translate: [along(x), along(y)],
        scale: along(size),
      }}
    >
      <Canvas style={{ width: TAG.width, height: TAG.height }} draw={USABLE} />
      <Text
        style={{
          position: "absolute",
          left: 0,
          right: 0,
          top: 32,
          textAlign: "center",
          fontSize: 24,
          lineHeight: 28,
          fontWeight: "600",
          color: PAPER_INK,
          translate: [0, along((t) => 18 * t)],
          scale: along((t) => 1 + 0.3 * t),
        }}
      >
        {`${list[i].percent}%`}
      </Text>
      <View style={{ position: "absolute", left: 0, right: 0, top: 66, opacity: along((t) => 1 - Math.min(1, t * 3)) }}>
        <TagText vouchers={props.vouchers} i={i} color={PAPER_INK} />
      </View>
    </View>
  );
}

function TagText(props: { vouchers: Vouchers; i: number; color: string }) {
  return (
    <>
      <Text style={{ textAlign: "center", fontSize: 13, lineHeight: 17, fontWeight: "600", color: props.color }}>
        {props.vouchers.list[props.i].code}
      </Text>
      <Text style={{ textAlign: "center", fontSize: 12, lineHeight: 16, color: props.color }}>{props.vouchers.terms(props.i)}</Text>
    </>
  );
}

/** The bill's last line and the tags under it: the way of a tag is all in here. */
function VoucherLine(props: { vouchers: Vouchers }) {
  const {
    list,
    used,
    latest,
    saving,
    line,
    pitch,
    typing,
    code,
    said,
    usable,
    shown,
    resting,
    empty,
    row,
    field,
    tags,
    focus,
    type,
    remove,
    use,
    enter,
    terms,
    scroll,
    codeRef,
  } = props.vouchers;
  return (
    <View>
      <View style={{ height: 52, borderBottomLeftRadius: 18, borderBottomRightRadius: 18, backgroundColor: CARD }}>
        <Text style={{ position: "absolute", left: 16, top: 16, fontSize: 15, lineHeight: 20, color: SOFT, opacity: empty }}>
          {used() < 0 ? "Pick a voucher below" : ""}
        </Text>
        <View
          accessibilityElementsHidden={used() < 0}
          importantForAccessibility={used() < 0 ? "no-hide-descendants" : "auto"}
          style={{
            pointerEvents: used() < 0 ? "none" : "auto",
            position: "absolute",
            left: 60,
            right: 12,
            top: 0,
            height: 52,
            flexDirection: "row",
            alignItems: "center",
            opacity: line,
          }}
        >
          <Text style={{ flex: 1, fontSize: 15, fontWeight: "500", color: TEXT }}>{list[latest()].code}</Text>
          <Text
            style={{ fontSize: 15, fontWeight: "500", fontVariant: ["tabular-nums"], color: PAPER }}
          >{`−${money(saving(latest()))}`}</Text>
          <Button
            testID="remove"
            disabled={used() < 0}
            accessibilityLabel={`Take off voucher ${list[latest()].code}`}
            hitSlop={8}
            onPress={() => {
              const i = used();
              remove();
              focus(() => tags[i]);
            }}
            class={LINK}
            style={{ marginLeft: 8, width: 28, height: 28, alignItems: "center", justifyContent: "center" }}
          >
            <Icon name="close" size={16} tint={SOFT} />
          </Button>
        </View>
      </View>

      <View
        accessibilityElementsHidden={typing()}
        importantForAccessibility={typing() ? "no-hide-descendants" : "auto"}
        style={{ pointerEvents: typing() ? "none" : "auto", marginTop: TAG.top - 52 - 6, marginLeft: -6, marginRight: -6, opacity: row }}
      >
        <Scroll
          horizontal
          scrollbar={false}
          onScroll={(e) => scroll(e.offset.x)}
          style={{ height: TAG.height + 12 }}
          contentStyle={{ width: (shown().length - 1) * pitch() + TAG.width + 12, height: TAG.height + 12 }}
        >
          <Each of={shown()}>
            {(i) => (
              <Button
                ref={(r) => (tags[i()] = r)}
                testID={`voucher-${i()}`}
                focusable={!typing()}
                accessibilityLabel={`${used() === i() ? "Take off" : "Use"} voucher ${list[i()].code}, ${list[i()].percent}% off, ${terms(i())}`}
                onPress={() => use(i())}
                class={`transition-transform duration-100 active:scale-[0.97] motion-reduce:transition-none ${RING}`}
                style={{ position: "absolute", left: 6 + i() * pitch(), top: 6, width: TAG.width, height: TAG.height, borderRadius: 10 }}
              >
                <View
                  style={{
                    position: "absolute",
                    left: 0,
                    top: 0,
                    right: 0,
                    bottom: 0,
                    borderRadius: 10,
                    borderWidth: 1,
                    borderColor: "#3a4f48",
                    alignItems: "center",
                    justifyContent: "center",
                    opacity: used() === i() ? 1 : 0,
                  }}
                >
                  <Text style={{ fontSize: 13, color: SOFT }}>In use</Text>
                </View>
                <View style={{ width: TAG.width, height: TAG.height, opacity: resting[i()] }}>
                  <Canvas style={{ width: TAG.width, height: TAG.height }} draw={usable(i()) ? USABLE : UNUSABLE} />
                  <Text
                    style={{
                      position: "absolute",
                      left: 0,
                      right: 0,
                      top: 32,
                      textAlign: "center",
                      fontSize: 24,
                      lineHeight: 28,
                      fontWeight: "600",
                      color: usable(i()) ? PAPER_INK : SOFT,
                    }}
                  >{`${list[i()].percent}%`}</Text>
                  <View style={{ position: "absolute", left: 0, right: 0, top: 66 }}>
                    <TagText vouchers={props.vouchers} i={i()} color={usable(i()) ? PAPER_INK : SOFT} />
                  </View>
                </View>
              </Button>
            )}
          </Each>
        </Scroll>
      </View>

      <View
        accessibilityElementsHidden={!typing()}
        importantForAccessibility={typing() ? "auto" : "no-hide-descendants"}
        style={{
          pointerEvents: typing() ? "auto" : "none",
          position: "absolute",
          left: 0,
          right: 0,
          top: TAG.top + 26,
          height: 56,
          borderRadius: 14,
          borderWidth: 1,
          borderColor: "#3a4f48",
          flexDirection: "row",
          alignItems: "center",
          paddingRight: 7,
          opacity: field,
        }}
      >
        <If when={typing()}>
          <Input
            autoFocus
            value={code()}
            onChange={({ value }) => {
              code.set(value);
              if (value) said.set("");
            }}
            onSubmit={enter}
            submitBehavior="submit"
            autoCapitalize="characters"
            autoCorrect={false}
            returnKeyType="done"
            placeholder="Voucher code"
            accessibilityLabel="Voucher code"
            style={{ flex: 1, height: 54, paddingLeft: 16, fontSize: 16, color: TEXT, placeholderColor: SOFT }}
          />
        </If>
        <Button
          disabled={!typing() || !code().trim()}
          onPress={enter}
          class={`bg-[#f1ede2] active:bg-[#d8d3c6] disabled:bg-[#1f302c] ${RING}`}
          style={{ height: 40, paddingLeft: 18, paddingRight: 18, borderRadius: 9, justifyContent: "center" }}
        >
          <Text style={{ fontSize: 15, fontWeight: "600", color: code().trim() ? INK : SOFT }}>Use</Text>
        </Button>
      </View>

      <View style={{ marginTop: 4, height: 32, flexDirection: "row", alignItems: "center" }}>
        <Text accessibilityLiveRegion="polite" style={{ flex: 1, fontSize: 14, lineHeight: 20, color: TEXT }}>
          {said()}
        </Text>
        <Button
          ref={codeRef}
          onPress={() => type(!typing())}
          hitSlop={8}
          class={LINK}
          style={{ height: 32, marginRight: -8, paddingLeft: 8, paddingRight: 8, justifyContent: "center" }}
        >
          <Text style={{ fontSize: 15, fontWeight: "500", color: TEXT }}>{typing() ? "Cancel" : "Enter code"}</Text>
        </Button>
      </View>

      <View
        accessibilityElementsHidden
        importantForAccessibility="no-hide-descendants"
        style={{ pointerEvents: "none", position: "absolute", left: 0, top: 0, right: 0, bottom: 0 }}
      >
        <Each of={list.map((_, i) => i)}>{(i) => <MovingTag vouchers={props.vouchers} i={i()} />}</Each>
      </View>
    </View>
  );
}

// The page: a night on the ferry.

const VOUCHERS: Voucher[] = [
  { code: "TIDE20", percent: 20 },
  { code: "CALM10", percent: 10 },
  { code: "CREW30", percent: 30, from: 200 },
  { code: "FERN15", percent: 15, ended: "1 Dec" },
  { code: "NORTH25", percent: 25, hidden: true },
];
const BERTH = 64;
const BREAKFAST = 9;

function BillLine(props: { name: string; price: string }) {
  return (
    <View style={{ height: 32, flexDirection: "row", alignItems: "center", justifyContent: "space-between" }}>
      <Text style={{ fontSize: 15, color: SOFT }}>{props.name}</Text>
      <Text style={{ fontSize: 15, fontVariant: ["tabular-nums"], color: TEXT }}>{props.price}</Text>
    </View>
  );
}

function Booking() {
  const width = () => Math.min(windowSize().width, 430) - 40;
  const travellers = signal(2);
  const breakfast = signal(true);
  const paid = signal(false);
  const fare = () => travellers() * (BERTH + (breakfast() ? BREAKFAST : 0));
  const vouchers = createVouchers(VOUCHERS, fare, width, () => paid.set(false));
  const { used, latest, saving, line } = vouchers;
  const total = () => fare() - saving(used());
  /** The total in one sentence, for screen readers: with the amount, and again when it changes. */
  const spoken = () => `Total ${money(total())}${used() < 0 ? "" : `, you save ${money(saving(used()))}`}`;
  let told = spoken();
  effect(() => {
    if (spoken() === told) return;
    told = spoken();
    announce(told);
  });
  const reprice = () => {
    paid.set(false);
    vouchers.check();
  };

  return (
    <Scroll
      style={{ flex: 1, backgroundColor: INK }}
      contentStyle={{ minHeight: windowSize().height, alignItems: "center", justifyContent: "center", paddingTop: 48, paddingBottom: 32 }}
    >
      <View style={{ width: width() }}>
        <Text role="header" style={{ fontSize: 26, lineHeight: 32, fontWeight: "600", color: TEXT }}>Skerrow to Aldhaven</Text>
        <Text style={{ marginTop: 4, fontSize: 15, lineHeight: 20, color: SOFT }}>Night ferry, Fri 9 Jan, 21:40 to 06:15</Text>

        <View style={{ marginTop: 20, borderTopWidth: 1, borderBottomWidth: 1, borderColor: LINE }}>
          <View style={{ height: 56, flexDirection: "row", alignItems: "center" }}>
            <Text style={{ flex: 1, fontSize: 16, color: TEXT }}>Travellers</Text>
            <Each of={[-1, 1]}>
              {(step) => {
                const stuck = () => travellers() + step() < 1 || travellers() + step() > 4;
                return (
                  <>
                    <If when={step() > 0}>
                      <Text
                        style={{
                          width: 34,
                          textAlign: "center",
                          fontSize: 16,
                          fontWeight: "600",
                          fontVariant: ["tabular-nums"],
                          color: TEXT,
                        }}
                      >
                        {String(travellers())}
                      </Text>
                    </If>
                    <Button
                      accessibilityLabel={step() > 0 ? "One more traveller" : "One traveller less"}
                      hitSlop={6}
                      disabled={stuck()}
                      onPress={() => {
                        travellers.set(travellers() + step());
                        reprice();
                      }}
                      class={`bg-[#1f302c] transition-transform duration-100 hover:bg-[#2a3f39] active:scale-[0.97] motion-reduce:transition-none ${RING}`}
                      style={{ width: 32, height: 32, borderRadius: 10, alignItems: "center", justifyContent: "center" }}
                    >
                      <Icon name={step() > 0 ? "plus" : "minus"} size={16} tint={stuck() ? "#5d6f69" : TEXT} />
                    </Button>
                  </>
                );
              }}
            </Each>
          </View>
          <View style={{ height: 1, backgroundColor: LINE }} />
          <View style={{ height: 56, flexDirection: "row", alignItems: "center" }}>
            <Text style={{ flex: 1, fontSize: 16, color: TEXT }}>Breakfast on board</Text>
            <Switch
              accessibilityLabel="Breakfast on board"
              checked={breakfast()}
              onChange={({ checked }) => {
                breakfast.set(checked);
                reprice();
              }}
              class={`transition-colors duration-150 motion-reduce:transition-none ${RING}`}
              style={{ width: 46, height: 28, borderRadius: 14, backgroundColor: breakfast() ? "#5f9c86" : "#33473f" }}
            >
              <View
                class="transition-transform duration-150 motion-reduce:transition-none"
                style={{
                  position: "absolute",
                  left: 3,
                  top: 3,
                  width: 22,
                  height: 22,
                  borderRadius: 11,
                  backgroundColor: TEXT,
                  translate: [breakfast() ? 18 : 0, 0],
                }}
              />
            </Switch>
          </View>
        </View>

        <View
          style={{
            marginTop: 20,
            paddingTop: 14,
            paddingLeft: 16,
            paddingRight: 16,
            borderTopLeftRadius: 18,
            borderTopRightRadius: 18,
            backgroundColor: CARD,
          }}
        >
          <View accessible role="image" accessibilityLabel={spoken()}>
            <View
              accessibilityElementsHidden
              importantForAccessibility="no-hide-descendants"
              style={{ flexDirection: "row", justifyContent: "space-between" }}
            >
              <Text style={{ fontSize: 15, lineHeight: 20, color: SOFT }}>Total</Text>
              <Text
                style={{ fontSize: 15, lineHeight: 20, fontWeight: "500", color: PAPER, opacity: line }}
              >{`You save ${money(saving(latest()))}`}</Text>
            </View>
            <RollingTotal amount={total()} size={40} line={48} />
          </View>
          <View style={{ marginTop: 10, paddingTop: 6, paddingBottom: 6, borderTopWidth: 1, borderBottomWidth: 1, borderColor: LINE }}>
            <BillLine name={travellers() === 1 ? "1 berth" : `${travellers()} berths`} price={money(travellers() * BERTH)} />
            <BillLine name="Breakfast" price={breakfast() ? money(travellers() * BREAKFAST) : "None"} />
          </View>
        </View>

        <VoucherLine vouchers={vouchers} />

        <Button
          onPress={() => paid.set(true)}
          class={`bg-[#f1ede2] transition-transform duration-100 hover:bg-[#fffaf0] active:scale-[0.97] motion-reduce:transition-none ${RING}`}
          style={{
            marginTop: 20,
            height: 54,
            borderRadius: 14,
            flexDirection: "row",
            alignItems: "center",
            justifyContent: "center",
            gap: 6,
          }}
        >
          <If when={paid()}>
            <Icon name="check" size={18} tint={INK} />
          </If>
          <Text style={{ fontSize: 17, fontWeight: "600", color: INK }}>{paid() ? "Paid" : "Pay now"}</Text>
        </Button>
      </View>
    </Scroll>
  );
}

function App() {
  setColorScheme("dark");
  return <Booking />;
}

mount(App);
