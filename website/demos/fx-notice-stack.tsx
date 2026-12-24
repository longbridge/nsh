// A day's notices on a phone, in piles by sender. A press opens a pile like a hand
// of cards. What the finger moves is what goes: a closed pile as a whole, one card
// of an open pile; to the left it is cleared, to the right it is put off until the
// evening. Undo goes all the way back.
//
// A new notice never moves what is on the screen. On a closed pile it lands on top,
// which takes no room. Where it would push something away (an open pile, a pile under
// a finger, a sender without a pile) it waits, and a small button says so.
//
// What to take: `createNotices` holds what is where, with its undo. `place`
// turns that into positions, and `Card` is the one the finger throws.
import {
  announce,
  cleanup,
  computed,
  createAnimatedValue,
  Easing,
  effect,
  type JSX,
  type KeyEvent,
  mount,
  type PanEvent,
  reduceMotion,
  Scroll,
  type ScrollRef,
  setColorScheme,
  signal,
  Text,
  type TextStyle,
  View,
  type ViewRef,
  type ViewStyle,
  windowSize,
} from "nsh";
import { Button } from "nsh/base";

// ---------------------------------------------------------------------------
// Notices

type Sender = { id: string; name: string; color: string };
type Where = "here" | "waiting" | "evening" | "cleared";
type Notice = { id: number; from: string; title: string; text: string; time: string; where: Where };

const SENDERS: Sender[] = [
  { id: "library", name: "Library", color: "#7a5c2e" },
  { id: "orla", name: "Orla", color: "#8a3f5c" },
  { id: "home", name: "Home", color: "#2f6b62" },
  { id: "parcels", name: "Parcels", color: "#8a5220" },
  { id: "club", name: "Allotment club", color: "#4c6b2c" },
  { id: "calendar", name: "Calendar", color: "#3f5794" },
];
const TODAY: Omit<Notice, "id" | "where">[] = [
  { from: "orla", title: "Are you still on for seven?", text: "I can also do half past if the train is late again.", time: "16:52" },
  { from: "orla", title: "Bring the blue folder", text: "It is on the shelf by the door, under the hats.", time: "16:40" },
  { from: "orla", title: "Photo", text: "The dog, asleep in the laundry basket", time: "15:18" },
  { from: "home", title: "The washing is done", text: "Finished at 16:31. The door is unlocked.", time: "16:31" },
  { from: "home", title: "Kitchen window is open", text: "Rain is expected from 19:00.", time: "14:05" },
  { from: "parcels", title: "Out for delivery", text: "One parcel, between 17:00 and 19:00.", time: "13:47" },
  { from: "club", title: "Who has the long ladder?", text: "The plum tree at plot 9 needs it before Sunday.", time: "12:30" },
  { from: "club", title: "Water is off on Friday", text: "From 8:00 to noon. Fill your barrels tomorrow.", time: "11:12" },
  { from: "club", title: "Seed swap moved to the shed", text: "Same day, same time, less wind.", time: "10:20" },
  { from: "club", title: "Three bags of compost left", text: "By the gate, first come, first served.", time: "9:03" },
  { from: "calendar", title: "Dentist tomorrow, 8:40", text: "Two stops by bus. Leave at 8:15.", time: "9:00" },
];
/** What comes in while one looks, by the seconds it takes. */
const LATER: [number, Omit<Notice, "id" | "where">][] = [
  [6, { from: "orla", title: "Train is on time", text: "So seven it is. See you at the station.", time: "now" }],
  [13, { from: "parcels", title: "Two stops away", text: "Your parcel arrives in about 10 minutes.", time: "now" }],
  [20, { from: "library", title: "Your book is ready", text: "The Keeper's Garden, held until 12 June.", time: "now" }],
  [28, { from: "club", title: "Ladder found", text: "It was behind the shed all along.", time: "now" }],
];

type Change = { ids: number[]; from: Where; text: string };

function createNotices() {
  const all = signal<Notice[]>(TODAY.map((n, id) => ({ ...n, id, where: "here" })));
  const open = signal<string[]>([]);
  const held = signal<string | null>(null);
  const history = signal<Change[]>([]);
  const put = (ids: number[], where: Where) => all.set(all().map((n) => (ids.includes(n.id) ? { ...n, where } : n)));
  const of = (from: string, where: Where = "here") => all().filter((n) => n.from === from && n.where === where);

  /** Lets in what takes no room. */
  const settle = () => {
    const empty = !all().some((n) => n.where === "here");
    const ids = all().filter(
      (n) => n.where === "waiting" && held() !== n.from && !open().includes(n.from) && (empty || of(n.from).length > 0),
    );
    if (ids.length)
      put(
        ids.map((n) => n.id),
        "here",
      );
  };
  const name = (from: string) => SENDERS.find((s) => s.id === from)!.name;
  const count = new Map<Where, string>([["cleared", "cleared"], ["evening", "put off until 18:00"]]);

  return {
    all,
    open,
    history,
    of,
    /** Notices of senders without a pile, that would push the others down. */
    outside: computed(() => all().filter((n) => n.where === "waiting" && !of(n.from).length)),
    move: (ids: number[], to: "cleared" | "evening") => {
      const first = all().find((n) => n.id === ids[0]);
      if (!first) return;
      const from = first.from, text = `${name(from)}: ${ids.length} ${count.get(to)}`;
      put(ids, to);
      if (!of(from).length) open.set(open().filter((f) => f !== from));
      history.set([...history(), { ids, from: "here", text }]);
      announce(text);
      settle();
    },
    clearAll: () => {
      const ids = all().filter((n) => n.where === "here").map((n) => n.id);
      put(ids, "cleared");
      open.set([]);
      history.set([...history(), { ids, from: "here", text: `${ids.length} notices cleared` }]);
      settle();
    },
    undo: () => {
      const last = history()[history().length - 1];
      if (!last) return;
      put(last.ids, last.from);
      history.set(history().slice(0, -1));
    },
    /** Brings back what was put off. */
    now: (from: string) => {
      const ids = of(from, "evening").map((n) => n.id);
      put(ids, "here");
      history.set([...history(), { ids, from: "evening", text: `${name(from)}: back from the evening` }]);
    },
    let: (ids: number[]) => put(ids, "here"),
    toggle: (from: string) => {
      open.set(open().includes(from) ? open().filter((f) => f !== from) : [...open(), from]);
      settle();
    },
    hold: (from: string | null) => {
      held.set(from);
      if (!from) settle();
    },
    arrive: (n: Omit<Notice, "id" | "where">) => {
      // Someone put off until the evening stays put off.
      const away = of(n.from, "evening").length > 0 && !of(n.from).length;
      all.set([{ ...n, id: all().length, where: away ? "evening" : "waiting" }, ...all()]);
      settle();
    },
  };
}
type Notices = ReturnType<typeof createNotices>;

// ---------------------------------------------------------------------------
// Positions

const HEAD = 40;
const CARD = 70;
const GAP = 8; // between the cards of an open pile
const PEEK = 9; // what shows of a card under another
const BETWEEN = 5;
const LATE = 56; // a row of the evening

type Place = { top: number; depth: number; open: boolean };

/** Where everything is, from the notices alone. */
function place(notices: Notices) {
  const cards = new Map<number, Place>();
  const heads = new Map<string, number>();
  let y = 0;
  for (const { id } of SENDERS) {
    const pile = notices.of(id), open = notices.open().includes(id);
    if (!pile.length) continue;
    heads.set(id, y);
    y += HEAD;
    pile.forEach((n, i) => cards.set(n.id, { top: y + (open ? i * (CARD + GAP) : Math.min(i, 2) * PEEK), depth: i, open }));
    y += CARD + (open ? (pile.length - 1) * (CARD + GAP) + 13 : 2 * PEEK) + BETWEEN; // a closed pile has room for one more
  }
  return { cards, heads, end: y };
}

// ---------------------------------------------------------------------------
// Look

const PAGE = "#e8ebf0";
const TEXT = "#1d2230";
const MUTED = "#586074";
const LATER_INK = "#36458c";
const CLEAR_INK = "#94321f";
const BODY: TextStyle = { fontSize: 14, lineHeight: 19, color: MUTED };
const LABEL: TextStyle = { fontSize: 14, lineHeight: 20, fontWeight: "600", color: TEXT };
const FOCUS: ViewStyle = { outlineWidth: 2, outlineColor: TEXT, outlineOffset: 2 };
const PRESS = "active:scale-[0.97] transition duration-150 ease-out";
/** Settles in about 280 ms without passing its target. */
const SETTLE = { stiffness: 360, damping: 38 };
/** How far a card is moved to go when let go. */
const FAR = 96;

function Mark(props: { sender: Sender }) {
  return (
    <View
      style={{
        width: 24,
        height: 24,
        borderRadius: 7,
        alignItems: "center",
        justifyContent: "center",
        backgroundColor: props.sender.color,
      }}
    >
      <Text style={{ fontSize: 13, lineHeight: 17, fontWeight: "700", color: "#ffffff" }}>{props.sender.name[0]}</Text>
    </View>
  );
}

function SmallButton(props: {
  id: string;
  label: string;
  says?: string;
  color?: string;
  fill?: string;
  ring?: string;
  ref?: (view: ViewRef) => void;
  onPress: () => void;
}) {
  return (
    <Button
      ref={(view: ViewRef) => props.ref?.(view)}
      testID={props.id}
      accessibilityLabel={props.says ?? props.label}
      onPress={props.onPress}
      hitSlop={{ top: 5, bottom: 5 }}
      class={PRESS}
      focusVisibleStyle={{ ...FOCUS, outlineColor: props.ring ?? TEXT, outlineOffset: 0 }}
      style={{ height: 34, paddingHorizontal: 10, borderRadius: 10, justifyContent: "center", backgroundColor: props.fill }}
    >
      <Text style={{ ...LABEL, color: props.color ?? TEXT }}>{props.label}</Text>
    </Button>
  );
}

/** A value that goes where `to` says: at once the first time, then on a spring. */
function createFollower(start: number, to: () => number | undefined) {
  const value = createAnimatedValue(start);
  effect(() => {
    const next = to();
    if (next === undefined) return;
    if (reduceMotion()) value.set(next);
    else value.spring(next, SETTLE);
  });
  return value;
}

// ---------------------------------------------------------------------------
// Piles

type Layout = ReturnType<typeof place>;
type Shared = {
  notices: Notices;
  layout: () => Layout;
  width: () => number;
  views: Map<number, ViewRef>;
  drags: Map<string, ReturnType<typeof createAnimatedValue>>;
  /** The notices that have shown once: only a new one comes down onto its pile. */
  seen: Set<number>;
  /** The side a notice left by, to come back from. */
  sides: Map<number, number>;
  /** Lets go of a card that went with its pile. */
  throws: Map<number, (from: number, velocity: number) => void>;
};

/** What letting go would do, in the room the card leaves. */
function Behind(props: { x: ReturnType<typeof createAnimatedValue>; many: boolean; on: boolean }) {
  const side = (label: string, ink: string, fill: string, way: 1 | -1) => {
    const at = (a: number, b: number): [number, number] => (way > 0 ? [a, b] : [-b, -a]);
    const range = (a: number, b: number) =>
      props.x.interpolate({ inputRange: at(a, b), outputRange: way > 0 ? [0, 1] : [1, 0], extrapolate: "clamp" });
    return (
      <View
        style={{
          position: "absolute",
          top: 0,
          bottom: 0,
          justifyContent: "center",
          opacity: range(26, 70),
          ...(way > 0 ? { left: 0 } : { right: 0 }),
        }}
      >
        <View style={{ height: 34, borderRadius: 10, paddingHorizontal: 11, justifyContent: "center" }}>
          <View
            style={{
              position: "absolute",
              left: 0,
              right: 0,
              top: 0,
              bottom: 0,
              borderRadius: 10,
              backgroundColor: fill,
              opacity: range(FAR - 8, FAR),
            }}
          />
          <Text style={{ ...LABEL, color: ink }}>{label}</Text>
        </View>
      </View>
    );
  };
  return (
    <View
      accessibilityElementsHidden
      style={{ position: "absolute", left: 0, right: 0, top: 0, height: CARD, pointerEvents: "none", opacity: props.on ? 1 : 0 }}
    >
      {side("Evening", LATER_INK, "#cfd6f0", 1)}
      {side(props.many ? "Clear all" : "Clear", CLEAR_INK, "#f2d3cb", -1)}
    </View>
  );
}

function Card(props: Shared & { notice: () => Notice; gone: (id: number) => void }) {
  const { notices, views, seen, sides, throws } = props, { id, from, title, text, time } = props.notice();
  const where = () => props.notice().where;
  const at = computed(() => props.layout().cards.get(id));
  const isOpen = () => at()?.open ?? false;
  const front = () => isOpen() || at()?.depth === 0;
  const drag = props.drags.get(from)!;
  const outside = () => (where() === "evening" ? 1 : -1) * (props.width() + 40);

  const first = at();
  // A new one comes down onto its pile; one that is brought back comes from where it went.
  const fresh = time === "now" && !seen.has(id);
  seen.add(id);
  const y = createFollower((first?.top ?? 0) - (fresh && !reduceMotion() ? 22 : 0), () => at()?.top);
  const scale = createFollower(1, () => at() && (isOpen() ? 1 : 1 - Math.min(at()!.depth, 3) * 0.045));
  const shown = createFollower(fresh ? 0 : 1, () => at() && (isOpen() || at()!.depth < 3 ? 1 : 0));
  const x = createAnimatedValue(sides.has(id) ? sides.get(id)! * (props.width() + 40) : 0);
  let speed = 0;
  effect(() => {
    if (where() === "here") {
      sides.delete(id);
      if (reduceMotion()) x.set(0);
      else x.spring(0, SETTLE);
      return;
    }
    const to = outside();
    sides.set(id, Math.sign(to));
    const done = reduceMotion() ? x.timing(to, { duration: 1 }) : x.spring(to, { stiffness: 210, damping: 30, velocity: speed });
    speed = 0;
    void done.then((r) => r.finished && props.gone(id));
  });

  // Opening, the cards turn a little about their lower left corner, as in a hand.
  const fan = createAnimatedValue(1);
  let was = isOpen();
  effect(() => {
    const now = isOpen();
    if (now === was) return;
    was = now;
    if (reduceMotion()) return;
    fan.set(0);
    fan.timing(1, { duration: 340 });
  });
  // One that lands on the card with the focus takes the focus over.
  let focused = false;
  effect(() => {
    if (front() || where() !== "here" || !focused) return;
    const top = notices.of(from)[0].id;
    requestAnimationFrame(() => views.get(top)?.focus());
  });

  const lean = Math.min(first?.depth ?? 0, 4) * 1.3;

  const all = () => (isOpen() ? [id] : notices.of(from).map((n) => n.id));
  const go = (to: "cleared" | "evening") => {
    const ids = all(), order = [...props.layout().cards.keys()];
    const next = order.slice(order.indexOf(id)).find((n) => !ids.includes(n)) ?? order.reverse().find((n) => !ids.includes(n));
    notices.move(ids, to);
    if (next !== undefined) requestAnimationFrame(() => views.get(next)?.focus());
  };
  const onPanEnd = (e: PanEvent) => {
    const moved = e.value?.x ?? 0, v = e.velocity.x;
    const goes = Math.abs(moved) > FAR ? v * moved > -200 * Math.abs(moved) : Math.abs(moved) > 24 && v * Math.sign(moved) > 650;
    const ids = all(), closed = !isOpen();
    if (goes) {
      if (closed) {
        // From here each card moves by itself, so one that lands now is not carried off.
        for (const n of ids) throws.get(n)?.(moved, v);
        drag.set(0);
      } else speed = v;
      notices.move(ids, moved > 0 ? "evening" : "cleared");
    } else (closed ? drag : x).spring(0, { ...SETTLE, velocity: v });
    notices.hold(null);
  };
  throws.set(id, (from, v) => {
    x.set(from);
    speed = v;
  });
  cleanup(() => {
    throws.delete(id);
    views.delete(id);
  });
  const count = () => notices.of(from).length;
  const label = () =>
    isOpen() || count() === 1
      ? `${title}. ${text} ${time}`
      : `${SENDERS.find((s) => s.id === from)!.name}, ${count()} notices. ${title}. ${text} ${time}. Opens the pile`;

  return (
    <View
      style={{
        position: "absolute",
        left: 0,
        right: 0,
        top: 0,
        height: CARD,
        zIndex: 50 - Math.min(at()?.depth ?? 0, 40),
        pointerEvents: front() && where() === "here" ? "auto" : "none",
        transform: [{ translateY: y }],
      }}
    >
      <Behind x={x} many={false} on={isOpen() && where() === "here"} />
      <View
        onKeyDown={(e: KeyEvent) => {
          if (e.key === "Delete" || e.key === "Backspace") go("cleared");
          else if (e.key === "Escape" && isOpen()) {
            const top = notices.of(from)[0].id;
            notices.toggle(from);
            requestAnimationFrame(() => views.get(top)?.focus());
          }
        }}
        onTouchStart={() => notices.hold(from)}
        onTouchEnd={() => notices.hold(null)}
        pan={{ x: isOpen() ? x : drag }}
        panActivation={{ activeOffsetX: 4 }} // up and down scrolls the list
        onPanStart={() => notices.hold(from)}
        onPanEnd={onPanEnd}
        style={{
          height: CARD,
          opacity: shown,
          transformOrigin: "0% 100%",
          transform: [
            { translateX: drag },
            { translateX: x },
            { rotate: fan.interpolate({ inputRange: [0, 0.4, 1], outputRange: ["0deg", `${-lean}deg`, "0deg"] }) },
          ],
        }}
      >
        <View style={{ flex: 1, transform: [{ scale }] }}>
          <Button
            ref={(view: ViewRef) => views.set(id, view)}
            testID={`notice-${id}`}
            accessibilityLabel={label()}
            accessibilityElementsHidden={!front() || where() !== "here"}
            focusable={front() && where() === "here"}
            accessibilityActions={[{ name: "clear", label: "Clear" }, { name: "evening", label: "Put off until the evening" }]}
            onAccessibilityAction={(e) => go(e.actionName === "clear" ? "cleared" : "evening")}
            onPress={() => !isOpen() && count() > 1 && notices.toggle(from)}
            onFocusIn={() => (focused = true)}
            onFocusOut={() => (focused = false)}
            focusVisibleStyle={FOCUS}
            style={{
              flex: 1,
              borderRadius: 16,
              paddingHorizontal: 14,
              justifyContent: "center",
              backgroundColor: "#ffffff",
              boxShadow: "0 1px 2px rgba(28,34,54,0.10), 0 3px 10px rgba(28,34,54,0.06)",
            }}
          >
            <View style={{ flexDirection: "row", gap: 10 }}>
              <Text style={{ flex: 1, fontSize: 15.5, lineHeight: 21, fontWeight: "600", color: TEXT, numberOfLines: 1 }}>{title}</Text>
              <Text style={{ ...BODY, lineHeight: 21, fontVariant: ["tabular-nums"] }}>{time}</Text>
            </View>
            <Text style={{ ...BODY, numberOfLines: 1 }}>{text}</Text>
          </Button>
        </View>
      </View>
    </View>
  );
}

function PileHead(props: Shared & { sender: Sender; show: (top: number) => void; hand: () => void }) {
  const { notices, sender } = props;
  const top = () => props.layout().heads.get(sender.id);
  const y = createFollower(top() ?? 0, top);
  const pile = () => notices.of(sender.id);
  const isOpen = () => notices.open().includes(sender.id);
  const waiting = () => notices.of(sender.id, "waiting");
  const here = () => top() !== undefined;
  const toggle = () => {
    if (isOpen()) props.show(top()!);
    notices.toggle(sender.id);
  };
  return (
    <View
      accessibilityElementsHidden={!here()}
      style={{
        position: "absolute",
        left: 0,
        right: 0,
        top: 0,
        height: HEAD,
        flexDirection: "row",
        alignItems: "center",
        opacity: here() ? 1 : 0,
        pointerEvents: here() ? "auto" : "none",
        transitionDuration: 180,
        transform: [{ translateY: y }],
      }}
    >
      <View style={{ position: "absolute", left: 0, right: 0, top: HEAD }}>
        <Behind x={props.drags.get(sender.id)!} many={pile().length > 1} on={here()} />
      </View>
      <Button
        testID={`pile-${sender.id}`}
        disabled={!here()}
        onPress={toggle}
        accessibilityLabel={`${sender.name}, ${pile().length}`}
        accessibilityState={{ expanded: isOpen() }}
        focusVisibleStyle={{ ...FOCUS, outlineOffset: -2 }}
        style={{ height: HEAD, flexDirection: "row", alignItems: "center", gap: 8, paddingHorizontal: 6, borderRadius: 10 }}
      >
        <Mark sender={sender} />
        <Text style={LABEL}>{sender.name}</Text>
        <Text style={{ ...LABEL, fontWeight: "400", color: MUTED }}>{pile().length > 1 ? String(pile().length) : ""}</Text>
      </Button>
      <View style={{ flex: 1 }} />
      <If when={isOpen()}>
        <If when={waiting().length > 0}>
          <SmallButton
            id={`new-${sender.id}`}
            label={`${waiting().length} new`}
            says={`Show ${waiting().length} new from ${sender.name}`}
            color="#ffffff"
            fill={LATER_INK}
            onPress={() => notices.let(waiting().map((n) => n.id))}
          />
        </If>
        <SmallButton
          id={`evening-${sender.id}`}
          label="Evening"
          says={`Put ${sender.name} off until the evening`}
          color={LATER_INK}
          onPress={() => (
            notices.move(
              pile().map((n) => n.id),
              "evening",
            ),
            props.hand()
          )}
        />
        <SmallButton
          id={`clear-${sender.id}`}
          label="Clear"
          says={`Clear ${sender.name}`}
          color={CLEAR_INK}
          onPress={() => (
            notices.move(
              pile().map((n) => n.id),
              "cleared",
            ),
            props.hand()
          )}
        />
      </If>
    </View>
  );
}

function Evening(props: { notices: Notices; top: () => number; hand: () => void }) {
  const y = createFollower(props.top(), props.top);
  const late = () => SENDERS.filter((s) => props.notices.of(s.id, "evening").length > 0);
  return (
    <View style={{ position: "absolute", left: 0, right: 0, top: 0, transform: [{ translateY: y }] }}>
      <If when={late().length > 0}>
        <Text role="header" style={{ ...LABEL, color: MUTED, height: 34, paddingTop: 6, paddingLeft: 6 }}>This evening, 18:00</Text>
        <View style={{ borderRadius: 16, backgroundColor: "#dde1ea", paddingVertical: 2 }}>
          <Each of={late()} key={(s: Sender) => s.id}>
            {(sender) => (
              <View style={{ height: LATE, flexDirection: "row", alignItems: "center", gap: 10, paddingLeft: 14, paddingRight: 6 }}>
                <Mark sender={sender()} />
                <Text style={LABEL}>{sender().name}</Text>
                <Text style={{ ...LABEL, flex: 1, fontWeight: "400", color: MUTED }}>
                  {String(props.notices.of(sender().id, "evening").length)}
                </Text>
                <SmallButton
                  id={`now-${sender().id}`}
                  label="Show now"
                  says={`Show ${sender().name} now`}
                  color={LATER_INK}
                  onPress={() => (props.notices.now(sender().id), props.hand())}
                />
              </View>
            )}
          </Each>
        </View>
      </If>
    </View>
  );
}

/** Its content comes in from a little below. */
function Appear(props: { style: ViewStyle; children?: JSX.Element }) {
  const shown = createAnimatedValue(reduceMotion() ? 1 : 0);
  shown.timing(1, { duration: 200, easing: Easing.out(Easing.quad) });
  return (
    <View
      style={{
        ...props.style,
        opacity: shown,
        transform: [{ translateY: shown.interpolate({ inputRange: [0, 1], outputRange: [10, 0] }) }],
      }}
    >
      {props.children}
    </View>
  );
}

function UndoBar(props: { notices: Notices; onRef: (undo: ViewRef) => void; done: () => void }) {
  const last = () => props.notices.history()[props.notices.history().length - 1];
  return (
    <If when={last() !== undefined}>
      <Appear style={{ position: "absolute", left: 16, right: 16, bottom: 18, alignItems: "center", pointerEvents: "box-none" }}>
        <View
          accessibilityLiveRegion="polite"
          style={{
            maxWidth: "100%",
            minHeight: 48,
            flexDirection: "row",
            alignItems: "center",
            gap: 6,
            paddingLeft: 18,
            paddingRight: 6,
            borderRadius: 16,
            backgroundColor: "#262c3d",
            boxShadow: "0 6px 22px rgba(28,34,54,0.24)",
          }}
        >
          <Text style={{ ...LABEL, flexShrink: 1, fontWeight: "400", color: "#eef0f6" }}>{last()?.text}</Text>
          <SmallButton
            id="undo"
            ref={props.onRef}
            label="Undo"
            color="#c3ceff"
            ring="#c3ceff"
            onPress={() => {
              props.notices.undo();
              if (!props.notices.history().length) props.done();
            }}
          />
        </View>
      </Appear>
    </If>
  );
}

function App() {
  setColorScheme("light");
  const notices = createNotices();
  const width = () => Math.min(windowSize().width, 460) - 28;
  const layout = computed(() => place(notices));
  const views = new Map<number, ViewRef>();
  const drags = new Map(SENDERS.map((s) => [s.id, createAnimatedValue(0)]));
  const seen = new Set(TODAY.map((_, i) => i));
  const sides: Shared["sides"] = new Map();
  const throws: Shared["throws"] = new Map();
  const shared: Shared = { notices, layout, width, views, drags, seen, sides, throws };
  // A card that goes keeps its view until it is out of sight.
  const kept = signal<number[]>(notices.all().map((n) => n.id));
  effect(() => {
    const ids = notices.all().filter((n) => n.where === "here" && !kept().includes(n.id)).map((n) => n.id);
    if (ids.length) kept.set([...kept(), ...ids]);
  });
  const timers = LATER.map(([seconds, n]) => setTimeout(() => notices.arrive(n), seconds * 1000));
  cleanup(() => timers.forEach(clearTimeout));

  // A button that goes with its notices hands the keyboard to Undo.
  let undo: ViewRef | undefined;
  let focusing: ReturnType<typeof setTimeout> | undefined;
  cleanup(() => clearTimeout(focusing));
  const hand = () => (focusing = setTimeout(() => undo?.focus(), 0));

  let scroll: ScrollRef | undefined, offset = 0;
  const here = () => notices.all().filter((n) => n.where === "here").length;
  const late = () => SENDERS.filter((s) => notices.of(s.id, "evening").length > 0).length;
  const height = () => Math.max(layout().end, here() ? 0 : 150) + (late() ? 38 + late() * LATE : 0) + 90;
  const outside = () => notices.outside();

  return (
    <View
      onKeyDown={(e) => {
        if (e.key === "z" && (e.modifiers.platform || e.modifiers.control)) notices.undo();
      }}
      style={{ height: windowSize().height, backgroundColor: PAGE, alignItems: "center" }}
    >
      <View style={{ width: width() + 28, flex: 1 }}>
        <View style={{ height: 78, flexDirection: "row", alignItems: "flex-end", paddingHorizontal: 14, paddingBottom: 10, gap: 6 }}>
          <Text
            role="header"
            style={{ flex: 1, paddingLeft: 6, fontSize: 25, lineHeight: 34, fontWeight: "700", letterSpacing: -0.4, color: TEXT }}
          >
            Today
          </Text>
          <If when={outside().length > 0}>
            <SmallButton
              id="new"
              label={`${outside().length} new`}
              says={`Show ${outside().length} new`}
              color="#ffffff"
              fill={LATER_INK}
              onPress={() => {
                notices.let(outside().map((n) => n.id));
                scroll?.scrollTo({ y: 0, animated: !reduceMotion() });
              }}
            />
          </If>
          <If when={here() > 0}>
            <SmallButton id="clear-all" label="Clear all" onPress={() => (notices.clearAll(), hand())} />
          </If>
        </View>
        <Scroll ref={scroll} onScroll={(e) => (offset = e.offset.y)} style={{ flex: 1 }}>
          <View style={{ height: height(), marginHorizontal: 14 }}>
            <If when={!here()}>
              <Appear style={{ height: 140, alignItems: "center", justifyContent: "center", gap: 2 }}>
                <Text style={{ ...LABEL, fontSize: 16, lineHeight: 23 }}>Nothing waiting</Text>
                <Text style={BODY}>New notices show up here.</Text>
              </Appear>
            </If>
            <Each of={SENDERS}>
              {(sender) => (
                <>
                  <PileHead
                    {...shared}
                    hand={hand}
                    sender={sender()}
                    show={(top) => top < offset && scroll?.scrollTo({ y: top, animated: !reduceMotion() })}
                  />
                  <Each of={notices.all().filter((n) => n.from === sender().id && kept().includes(n.id))} key={(n: Notice) => n.id}>
                    {(notice) => <Card {...shared} notice={notice} gone={(id) => kept.set(kept().filter((k) => k !== id))} />}
                  </Each>
                </>
              )}
            </Each>
            <Evening hand={hand} notices={notices} top={() => (here() ? layout().end : 150)} />
          </View>
        </Scroll>
      </View>
      <UndoBar
        notices={notices}
        onRef={(view) => (undo = view)}
        done={() => requestAnimationFrame(() => views.get([...layout().cards.keys()][0])?.focus())}
      />
    </View>
  );
}

mount(App);
