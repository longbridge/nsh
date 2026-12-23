// Inspired by Coupon that turns into dust by Mehran (x.com/AetherMaker): https://kitesmotion.com/a/coupon-that-turns-into-dust-078451
import {
  type AnimatedValue,
  Canvas,
  type CanvasRenderingContext2D,
  createAnimatedValue,
  effect,
  keymap,
  mount,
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
import { Icon } from "./palette";

// A voucher that becomes a line of the bill. Vouchers hang under the bill as
// luggage tags: tap one and it moves up into the bill, small, next to what it
// takes off, while the total rolls to the new price. Taking it off brings it
// back to its place, and tapping another swaps the two.
//
// Each tag has one animated value, 0 in its place and 1 in the bill, and every
// change only gives a spring a new target. A spring turns around with the
// speed it has, so nothing has to be waited for: any tap counts, at any time.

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
const FIGURE = { width: 26, height: 48 };

type Voucher = { code: string; percent: number; from?: number; ended?: string };
const VOUCHERS: Voucher[] = [
  { code: "TIDE20", percent: 20 },
  { code: "CALM10", percent: 10 },
  { code: "CREW30", percent: 30, from: 200 },
  { code: "FERN15", percent: 15, ended: "1 Dec" },
  // Not on show until its code is entered.
  { code: "NORTH25", percent: 25 },
];
const HIDDEN = 4;
const BERTH = 64;
const BREAKFAST = 9;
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

/** One figure of the total: a strip of ten that turns to the one it shows. */
function Figure(props: { reel: AnimatedValue }) {
  return (
    <View style={{ width: FIGURE.width, height: FIGURE.height, overflow: "hidden" }}>
      <View style={{ translate: [0, props.reel.interpolate({ inputRange: [0, 9], outputRange: [0, -9 * FIGURE.height] })] }}>
        <Each of={[0, 1, 2, 3, 4, 5, 6, 7, 8, 9]}>{(n) => <Text style={{ ...BIG, width: FIGURE.width }}>{String(n())}</Text>}</Each>
      </View>
      <View style={{ position: "absolute", left: 0, right: 0, top: 0, height: 9, backgroundImage: `linear-gradient(180deg, ${CARD}, ${CARD}00)` }} />
      <View style={{ position: "absolute", left: 0, right: 0, bottom: 0, height: 9, backgroundImage: `linear-gradient(0deg, ${CARD}, ${CARD}00)` }} />
    </View>
  );
}
const BIG: TextStyle = { height: FIGURE.height, lineHeight: FIGURE.height, textAlign: "center", fontSize: 40, fontWeight: "600", fontVariant: ["tabular-nums"], color: TEXT };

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
  /** Four tags are as wide as the bill; more of them, or a narrow window, scroll. */
  const pitch = () => Math.max(TAG.width + 10, (width() - TAG.width) / 3);

  const travellers = signal(2);
  const breakfast = signal(true);
  const used = signal(-1);
  /** The one the bill's line speaks of, also while it fades. */
  const latest = signal(0);
  const typing = signal(false);
  const code = signal("");
  const found = signal(false);
  const said = signal("");
  const paid = signal(false);

  const fare = () => travellers() * (BERTH + (breakfast() ? BREAKFAST : 0));
  const saving = (i: number) => (i < 0 ? 0 : (fare() * VOUCHERS[i].percent) / 100);
  const total = () => fare() - saving(used());
  const missing = (i: number) => Math.max(0, (VOUCHERS[i].from ?? 0) - fare());
  const usable = (i: number) => !VOUCHERS[i].ended && missing(i) === 0;
  const shown = () => (found() ? [0, 1, 2, 3, HIDDEN] : [0, 1, 2, 3]);

  // Per tag: how far it is on its way, how much of the moving one and of the
  // one in the row is seen, and where its place in the row is now.
  const at = VOUCHERS.map(() => createAnimatedValue(0));
  const moving = VOUCHERS.map(() => createAnimatedValue(0));
  const resting = VOUCHERS.map(() => createAnimatedValue(1));
  const place = VOUCHERS.map((_, i) => signal(i * pitch()));
  const away = VOUCHERS.map(() => false);
  let scrolled = 0;

  const line = createAnimatedValue(0);
  const empty = createAnimatedValue(1);
  const row = createAnimatedValue(1);
  const field = createAnimatedValue(0);
  // The total: hundreds, tens, ones, tenths, hundredths, and whether it has hundreds.
  const reels = [1, 4, 6, 0, 0].map((n) => createAnimatedValue(n));
  const wide = createAnimatedValue(1);

  const tags: (ViewRef | undefined)[] = [];
  let codeButton: ViewRef | undefined;
  let turning: ReturnType<typeof setTimeout> | undefined;
  /** The control that was pressed is gone: the focus goes to the one that took its place. */
  const focus = (to: () => ViewRef | undefined) => void setTimeout(() => to()?.focus(), 0);

  const turn = (delay = 0) => {
    clearTimeout(turning);
    const go = () => {
      const cents = Math.round(total() * 100);
      // The later the figure, the later it settles: they stop from left to right.
      reels.forEach((reel, i) => glide(reel, Math.floor(cents / 10 ** (4 - i)) % 10, 22 - i * 1.6));
      glide(wide, cents >= 10000 ? 1 : 0, 22);
    };
    if (delay && !reduceMotion()) turning = setTimeout(go, delay);
    else go();
  };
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
    said.set(on ? "Try NORTH25" : "");
    fade(field, on ? 1 : 0, on ? 160 : 90, on ? 60 : 0);
    fade(row, on ? 0 : 1, on ? 90 : 160, on ? 0 : 60);
  };
  const remove = () => {
    const i = used();
    if (i < 0) return;
    used.set(-1);
    paid.set(false);
    said.set("");
    goHome(i);
    showLine();
    turn();
  };
  const use = (i: number) => {
    const { code, ended } = VOUCHERS[i];
    if (used() === i) return remove();
    if (ended) return said.set(`${code} ended on ${ended}`);
    if (missing(i) > 0) return said.set(`Add ${money(missing(i))} more to use ${code}`);
    const before = used();
    if (!away[i]) place[i].set(typing() ? 0 : i * pitch() - scrolled);
    away[i] = true;
    used.set(i);
    paid.set(false);
    said.set("");
    if (typing()) type(false);
    resting[i].set(0);
    moving[i].set(1);
    glide(at[i], 1);
    if (before >= 0) giveWay(before);
    showLine();
    turn(120);
  };
  const enter = () => {
    const entered = code().trim().toUpperCase();
    if (!entered) return;
    const i = VOUCHERS.findIndex((voucher) => voucher.code === entered);
    if (i < 0) return said.set(`There is no voucher ${entered}`);
    if (i === HIDDEN) found.set(true);
    if (i === used()) type(false);
    else use(i);
    if (!typing()) focus(() => tags[i]);
  };
  const reprice = () => {
    paid.set(false);
    const i = used();
    if (i < 0 || missing(i) === 0) return turn();
    remove();
    said.set(`${VOUCHERS[i].code} is off: it needs $${VOUCHERS[i].from}`);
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
    const { ended, from } = VOUCHERS[i];
    return ended ? `Ended ${ended}` : from ? `From $${from}` : "Any trip";
  };

  /** A tag on its way, or small in the bill. */
  const MovingTag = (props: { i: number }) => {
    const { i } = props;
    const steps = Array.from({ length: 25 }, (_, k) => k / 24);
    const size = (t: number) => 1 - (1 - SMALL.scale) * Math.min(1, t * 1.5);
    // Up into the bill's line first, then along it: over no other tag's text.
    const x = (t: number) => (SMALL.left - place[i]()) * t * t * (3 - 2 * t) - (TAG.width * (1 - size(t))) / 2;
    const y = (t: number) => (SMALL.top - TAG.top) * (1 - (1 - t) ** 4) - (TAG.height * (1 - size(t))) / 2;
    const along = (output: (t: number) => number) => at[i].interpolate({ inputRange: steps, outputRange: steps.map(output), extrapolate: "clamp" });
    return (
      <View style={{ position: "absolute", left: place[i](), top: TAG.top, width: TAG.width, height: TAG.height, opacity: moving[i], translate: [along(x), along(y)], scale: along(size) }}>
        <Canvas style={{ width: TAG.width, height: TAG.height }} draw={USABLE} />
        <Text
          style={{ position: "absolute", left: 0, right: 0, top: 32, textAlign: "center", fontSize: 24, lineHeight: 28, fontWeight: "600", color: PAPER_INK, translate: [0, along((t) => 18 * t)], scale: along((t) => 1 + 0.3 * t) }}
        >
          {`${VOUCHERS[i].percent}%`}
        </Text>
        <View style={{ position: "absolute", left: 0, right: 0, top: 66, opacity: along((t) => 1 - Math.min(1, t * 3)) }}>
          <TagText i={i} color={PAPER_INK} />
        </View>
      </View>
    );
  };
  const TagText = (props: { i: number; color: string }) => (
    <>
      <Text style={{ textAlign: "center", fontSize: 13, lineHeight: 17, fontWeight: "600", color: props.color }}>{VOUCHERS[props.i].code}</Text>
      <Text style={{ textAlign: "center", fontSize: 12, lineHeight: 16, color: props.color }}>{terms(props.i)}</Text>
    </>
  );

  return (
    <Scroll style={{ flex: 1, backgroundColor: INK }} contentStyle={{ minHeight: windowSize().height, alignItems: "center", justifyContent: "center", paddingTop: 48, paddingBottom: 32 }}>
      <View style={{ width: width() }}>
        <Text role="header" style={{ fontSize: 26, lineHeight: 32, fontWeight: "600", color: TEXT }}>Marlow to Eastbay</Text>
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
                      <Text style={{ width: 34, textAlign: "center", fontSize: 16, fontWeight: "600", fontVariant: ["tabular-nums"], color: TEXT }}>{String(travellers())}</Text>
                    </If>
                    <Button
                      testID={step() > 0 ? "more" : "less"}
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
              testID="breakfast"
              accessibilityLabel="Breakfast on board"
              checked={breakfast()}
              onChange={({ checked }) => {
                breakfast.set(checked);
                reprice();
              }}
              class={`transition-colors duration-150 motion-reduce:transition-none ${RING}`}
              style={{ width: 46, height: 28, borderRadius: 14, backgroundColor: breakfast() ? "#5f9c86" : "#33473f" }}
            >
              <View class="transition-transform duration-150 motion-reduce:transition-none" style={{ position: "absolute", left: 3, top: 3, width: 22, height: 22, borderRadius: 11, backgroundColor: TEXT, translate: [breakfast() ? 18 : 0, 0] }} />
            </Switch>
          </View>
        </View>

        <View style={{ marginTop: 20, paddingTop: 14, paddingLeft: 16, paddingRight: 16, borderTopLeftRadius: 18, borderTopRightRadius: 18, backgroundColor: CARD }}>
          <View accessible accessibilityLiveRegion="polite" accessibilityLabel={`Total ${money(total())}${used() < 0 ? "" : `, you save ${money(saving(used()))}`}`}>
            <View style={{ flexDirection: "row", justifyContent: "space-between" }}>
              <Text style={{ fontSize: 15, lineHeight: 20, color: SOFT }}>Total</Text>
              <Text style={{ fontSize: 15, lineHeight: 20, fontWeight: "500", color: PAPER, opacity: line }}>{`You save ${money(saving(latest()))}`}</Text>
            </View>
            <View style={{ height: FIGURE.height, flexDirection: "row" }}>
              <Text style={{ ...BIG, width: FIGURE.width }}>$</Text>
              <View style={{ opacity: wide }}>
                <Figure reel={reels[0]} />
              </View>
              <View style={{ flexDirection: "row", translate: [wide.interpolate({ inputRange: [0, 1], outputRange: [-FIGURE.width, 0] }), 0] }}>
                <Figure reel={reels[1]} />
                <Figure reel={reels[2]} />
                <Text style={{ ...BIG, width: 12 }}>.</Text>
                <Figure reel={reels[3]} />
                <Figure reel={reels[4]} />
              </View>
            </View>
          </View>
          <View style={{ marginTop: 10, paddingTop: 6, paddingBottom: 6, borderTopWidth: 1, borderBottomWidth: 1, borderColor: LINE }}>
            <BillLine name={travellers() === 1 ? "1 berth" : `${travellers()} berths`} price={money(travellers() * BERTH)} />
            <BillLine name="Breakfast" price={breakfast() ? money(travellers() * BREAKFAST) : "None"} />
          </View>
        </View>

        {/* The bill's last line and the tags under it: the way of a tag is all in here. */}
        <View>
          <View style={{ height: 52, borderBottomLeftRadius: 18, borderBottomRightRadius: 18, backgroundColor: CARD }}>
            <Text style={{ position: "absolute", left: 16, top: 16, fontSize: 15, lineHeight: 20, color: SOFT, opacity: empty }}>{used() < 0 ? "Pick a voucher below" : ""}</Text>
            <View
              accessibilityElementsHidden={used() < 0}
              importantForAccessibility={used() < 0 ? "no-hide-descendants" : "auto"}
              style={{ pointerEvents: used() < 0 ? "none" : "auto", position: "absolute", left: 60, right: 12, top: 0, height: 52, flexDirection: "row", alignItems: "center", opacity: line }}
            >
              <Text style={{ flex: 1, fontSize: 15, fontWeight: "500", color: TEXT }}>{VOUCHERS[latest()].code}</Text>
              <Text style={{ fontSize: 15, fontWeight: "500", fontVariant: ["tabular-nums"], color: PAPER }}>{`−${money(saving(latest()))}`}</Text>
              <Button
                testID="remove"
                disabled={used() < 0}
                accessibilityLabel={`Take off voucher ${VOUCHERS[latest()].code}`}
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
            <Scroll horizontal scrollbar={false} onScroll={(e) => (scrolled = e.offset.x)} style={{ height: TAG.height + 12 }} contentStyle={{ width: (shown().length - 1) * pitch() + TAG.width + 12, height: TAG.height + 12 }}>
              <Each of={shown()}>
                {(i) => (
                  <Button
                    ref={(r) => (tags[i()] = r)}
                    testID={`voucher-${i()}`}
                    focusable={!typing()}
                    accessibilityLabel={`${used() === i() ? "Take off" : "Use"} voucher ${VOUCHERS[i()].code}, ${VOUCHERS[i()].percent}% off, ${terms(i())}`}
                    onPress={() => use(i())}
                    class={`transition-transform duration-100 active:scale-[0.97] motion-reduce:transition-none ${RING}`}
                    style={{ position: "absolute", left: 6 + i() * pitch(), top: 6, width: TAG.width, height: TAG.height, borderRadius: 10 }}
                  >
                    <View style={{ position: "absolute", left: 0, top: 0, right: 0, bottom: 0, borderRadius: 10, borderWidth: 1, borderColor: "#3a4f48", alignItems: "center", justifyContent: "center", opacity: used() === i() ? 1 : 0 }}>
                      <Text style={{ fontSize: 13, color: SOFT }}>In use</Text>
                    </View>
                    <View style={{ width: TAG.width, height: TAG.height, opacity: resting[i()] }}>
                      <Canvas style={{ width: TAG.width, height: TAG.height }} draw={usable(i()) ? USABLE : UNUSABLE} />
                      <Text style={{ position: "absolute", left: 0, right: 0, top: 32, textAlign: "center", fontSize: 24, lineHeight: 28, fontWeight: "600", color: usable(i()) ? PAPER_INK : SOFT }}>{`${VOUCHERS[i()].percent}%`}</Text>
                      <View style={{ position: "absolute", left: 0, right: 0, top: 66 }}>
                        <TagText i={i()} color={usable(i()) ? PAPER_INK : SOFT} />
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
            style={{ pointerEvents: typing() ? "auto" : "none", position: "absolute", left: 0, right: 0, top: TAG.top + 26, height: 56, borderRadius: 14, borderWidth: 1, borderColor: "#3a4f48", flexDirection: "row", alignItems: "center", paddingRight: 7, opacity: field }}
          >
            <If when={typing()}>
              <Input
                testID="field"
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
              testID="apply"
              disabled={!typing() || !code().trim()}
              onPress={enter}
              class={`bg-[#f1ede2] active:bg-[#d8d3c6] disabled:bg-[#1f302c] ${RING}`}
              style={{ height: 40, paddingLeft: 18, paddingRight: 18, borderRadius: 9, justifyContent: "center" }}
            >
              <Text style={{ fontSize: 15, fontWeight: "600", color: code().trim() ? INK : SOFT }}>Use</Text>
            </Button>
          </View>

          <View style={{ marginTop: 4, height: 32, flexDirection: "row", alignItems: "center" }}>
            <Text accessibilityLiveRegion="polite" style={{ flex: 1, fontSize: 14, lineHeight: 20, color: TEXT }}>{said()}</Text>
            <Button ref={(r) => (codeButton = r)} testID="code" onPress={() => type(!typing())} hitSlop={8} class={LINK} style={{ height: 32, marginRight: -8, paddingLeft: 8, paddingRight: 8, justifyContent: "center" }}>
              <Text style={{ fontSize: 15, fontWeight: "500", color: TEXT }}>{typing() ? "Cancel" : "Enter code"}</Text>
            </Button>
          </View>

          <View accessibilityElementsHidden importantForAccessibility="no-hide-descendants" style={{ pointerEvents: "none", position: "absolute", left: 0, top: 0, right: 0, bottom: 0 }}>
            <Each of={VOUCHERS.map((_, i) => i)}>{(i) => <MovingTag i={i()} />}</Each>
          </View>
        </View>

        <Button
          testID="pay"
          onPress={() => paid.set(true)}
          class={`bg-[#f1ede2] transition-transform duration-100 hover:bg-[#fffaf0] active:scale-[0.97] motion-reduce:transition-none ${RING}`}
          style={{ marginTop: 20, height: 54, borderRadius: 14, flexDirection: "row", alignItems: "center", justifyContent: "center", gap: 6 }}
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
