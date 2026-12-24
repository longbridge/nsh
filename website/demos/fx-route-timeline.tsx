// Inspired by Subway route timeline that expands each step by prosku.a: https://kitesmotion.com/a/subway-route-timeline-that-expands-each-step-275001
//
// Where a parcel is, drawn as the way it travels. Every stretch keeps its scans on the line even while it is folded, as
// small ticks; opening it draws the ticks apart until each one stands beside its scan. The parcel sits on the line
// where it is now, and a new scan moves it on.
//
// What to take: `createParcel` holds the journey, `layOut` says where all of it goes, and one layout animation moves
// everything that changed place.
import {
  announce,
  cleanup,
  createAnimatedValue,
  Easing,
  Image,
  LayoutAnimation,
  mount,
  reduceMotion,
  safeArea,
  Scroll,
  setColorScheme,
  signal,
  Text,
  type TextStyle,
  View,
  type ViewStyle,
} from "nsh";
import { Button } from "nsh/base";

// ---------------------------------------------------------------------------------
// Data

interface Scan {
  text: string;
  time: string;
}
interface Leg {
  name: string;
  icon: keyof typeof ICONS;
  /** When it is, or was, on this stretch. */
  day: string;
  scans: Scan[];
}

const scans = (...lines: string[]): Scan[] =>
  lines.map((line) => {
    const [text, time] = line.split("|");
    return { text, time };
  });

const JOURNEY: Leg[] = [
  { name: "Collected in Aveiro", icon: "box", day: "Monday", scans: scans("Packed by the workshop|10:20 am", "Picked up|2:05 pm", "Left the Aveiro depot|6:40 pm") },
  {
    name: "Rail to Lyon",
    icon: "train",
    day: "Mon to Tue",
    scans: scans(
      "Loaded at Porto freight yard|9:15 pm",
      "Salamanca|2:30 am",
      "Crossed into France|8:10 am",
      "Bordeaux|11:45 am",
      "Clermont-Ferrand|5:20 pm",
      "Arrived in Lyon|8:55 pm",
    ),
  },
  { name: "Lyon sorting hall", icon: "hall", day: "Today", scans: scans("Unloaded|6:10 am", "Weighed and measured|7:25 am", "Sorted for Annecy|9:40 am", "Left the hall|11:30 am") },
  { name: "Road to Annecy", icon: "truck", day: "Today", scans: scans("On the A41|12:15 pm", "At the Annecy depot|1:50 pm") },
  { name: "Last stretch", icon: "van", day: "Tomorrow", scans: scans("On the van|8:30 am", "You are next|2:20 pm") },
];

// ---------------------------------------------------------------------------------
// State

type Refreshing = "idle" | "busy" | "failed";

/** `fetchScan` asks the carrier for the next scan; it rejects when there is no connection. */
function createParcel(legs: Leg[], start: number, fetchScan: () => Promise<void>) {
  const total = legs.reduce((n, leg) => n + leg.scans.length, 0);
  const firsts = legs.map((_, i) => legs.slice(0, i).reduce((n, leg) => n + leg.scans.length, 0));
  /** The latest scan, counted from the start of the journey; `total` is at the door. */
  const at = signal(start);
  const refreshing = signal<Refreshing>("idle");
  const legOf = (scan: number) => legs.findIndex((leg, i) => scan < firsts[i] + leg.scans.length);
  const open = signal<number[]>([legOf(start)]);

  return {
    legs,
    firsts,
    total,
    at,
    open,
    refreshing,
    /** The stretch it is on now; -1 once it is delivered. */
    now: () => legOf(at()),
    latest: () => legs[legOf(at())]?.scans[at() - firsts[legOf(at())]],
    toggle: (leg: number) => {
      if (!reduceMotion()) LayoutAnimation.configureNext(UNFOLD);
      open.set(open().includes(leg) ? open().filter((i) => i !== leg) : [...open(), leg]);
    },
    async refresh() {
      if (refreshing() === "busy") return;
      refreshing.set("busy");
      try {
        await fetchScan();
      } catch {
        refreshing.set("failed");
        announce("Could not update");
        return;
      }
      refreshing.set("idle");
      if (at() === total) return;
      const from = legOf(at());
      const to = legOf(at() + 1);
      if (!reduceMotion()) LayoutAnimation.configureNext(UNFOLD);
      at.set(at() + 1);
      // The parcel takes the open stretch along with it, unless the reader has folded it.
      if (to !== from && open().includes(from)) open.set([...open().filter((i) => i !== from), ...(to < 0 ? [] : [to])]);
      announce(to < 0 ? "Delivered" : legs[to].scans[at() - firsts[to]].text);
    },
  };
}
type Parcel = ReturnType<typeof createParcel>;

// ---------------------------------------------------------------------------------
// Where everything goes

const HEAD = 68;
const STEP = 38;
const NODE = 36;
/** The middle of the line, from the left. */
const RAIL = 38;

/** The heights of the stretches, and the middle of every scan's mark on the line. */
function layOut(parcel: Parcel) {
  let y = 0;
  const marks: number[] = [];
  const tops: number[] = [];
  const heights = parcel.legs.map((leg, i) => {
    tops.push(y);
    const open = parcel.open().includes(i);
    const n = leg.scans.length;
    leg.scans.forEach((_, s) => {
      // Folded, they share the gap between this stretch's icon and the next one's.
      const gap = HEAD - NODE;
      marks.push(y + (open ? HEAD + s * STEP + STEP / 2 - 6 : HEAD / 2 + NODE / 2 + ((s + 1) * gap) / (n + 1)));
    });
    const height = HEAD + (open ? n * STEP + 4 : 0);
    y += height;
    return height;
  });
  return { heights, tops, marks, door: y + HEAD / 2 };
}

// ---------------------------------------------------------------------------------
// Look

const INK = "#171a21";
const GRAY = "#636a78";
const PAGE = "#f5f6f9";
const LINE = "#d5d9e2";
const BLUE = "#2f4fd0";
const PALE = "#e7ebfb";
const RUST = "#b0410c";
const COLUMN = 480;

/** Settles in about 280 ms and never passes its place. */
const UNFOLD = {
  duration: 280,
  create: { type: "easeOut", property: "opacity", duration: 160 },
  update: { type: "spring", stiffness: 420, damping: 41, mass: 1 },
  delete: { type: "easeOut", property: "opacity", duration: 120 },
} as const;

const FOCUS: ViewStyle = { outlineWidth: 2, outlineColor: BLUE, outlineOffset: -2 };
const QUICK: ViewStyle = {
  transitionProperty: "colors, opacity, transform",
  transitionDuration: 180,
  transitionTimingFunction: "ease-out",
};
const TITLE: TextStyle = { fontSize: 16, lineHeight: 21, fontWeight: "600", letterSpacing: -0.2, color: INK, numberOfLines: 1 };
const NOTE: TextStyle = { fontSize: 13.5, lineHeight: 19, color: GRAY, numberOfLines: 1, fontVariant: ["tabular-nums"] };

const glyph = (d: string) =>
  `data:image/svg+xml,${encodeURIComponent(`<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24"><path d="${d}" fill="none" stroke="#000" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/></svg>`)}`;
const ICONS = {
  box: glyph("M12 3.5 19.5 7.5v9L12 20.5l-7.5-4v-9zM4.7 7.6 12 11.5l7.3-3.9M12 11.5v9M8.3 5.5l7.3 4"),
  train: glyph(
    "M8 4h8a2.5 2.5 0 0 1 2.5 2.5V14a3 3 0 0 1-3 3h-7a3 3 0 0 1-3-3V6.5A2.5 2.5 0 0 1 8 4zM5.5 11h13M9 14.1h.1M15 14.1h.1M8.5 17 6.5 20.5M15.5 17l2 3.5",
  ),
  hall: glyph("M4 20V9.5L12 4.5l8 5V20M8 20v-7.5h8V20M8 16h8"),
  truck: glyph(
    "M3.5 6.5h10V16h-10zM13.5 10h3.8l3.2 3.3V16h-7M7.5 18.3a1.8 1.8 0 1 0 0-3.6 1.8 1.8 0 0 0 0 3.6zM16.8 18.3a1.8 1.8 0 1 0 0-3.6 1.8 1.8 0 0 0 0 3.6z",
  ),
  van: glyph(
    "M3.5 16V8a1.5 1.5 0 0 1 1.5-1.5h9.5c2.5 0 4.2 2.5 5.5 5.5.4.9.5 2 .5 4zM13 6.5V12h7M7.5 18a1.8 1.8 0 1 0 0-3.6 1.8 1.8 0 0 0 0 3.6zM16.5 18a1.8 1.8 0 1 0 0-3.6 1.8 1.8 0 0 0 0 3.6z",
  ),
  door: glyph("M4.5 11 12 4.5l7.5 6.5M6.5 9.5V19.5h11V9.5M10.3 19.5v-5h3.4v5"),
  down: glyph("m6.5 9.5 5.5 5.5 5.5-5.5"),
  refresh: glyph("M19 12a7 7 0 1 1-2.2-5.1M19.2 4v4h-4"),
};

function Icon(props: { name: keyof typeof ICONS; size: number; color: string }) {
  return <Image src={ICONS[props.name]} fadeDuration={0} style={{ width: props.size, height: props.size, tintColor: props.color }} />;
}

// ---------------------------------------------------------------------------------
// The way

type Stage = "past" | "now" | "ahead";

function Node(props: { icon: keyof typeof ICONS; stage: Stage; top: number }) {
  return (
    <View
      style={{
        position: "absolute",
        left: RAIL - NODE / 2,
        top: props.top + (HEAD - NODE) / 2,
        width: NODE,
        height: NODE,
        borderRadius: NODE / 2,
        borderWidth: 1.5,
        alignItems: "center",
        justifyContent: "center",
        borderColor: props.stage === "ahead" ? LINE : BLUE,
        backgroundColor: props.stage === "past" ? BLUE : props.stage === "now" ? PALE : "#ffffff",
        ...QUICK,
      }}
    >
      <Icon name={props.icon} size={20} color={props.stage === "past" ? "#ffffff" : props.stage === "now" ? BLUE : GRAY} />
    </View>
  );
}

function LegRow(props: { parcel: Parcel; index: number; height: number }) {
  const leg = props.parcel.legs[props.index];
  const open = () => props.parcel.open().includes(props.index);
  const now = () => props.parcel.now() === props.index;
  const note = () => {
    // Folded, the stretch it is on still says the latest.
    if (now() && !open()) return `${props.parcel.latest()!.text}, ${props.parcel.latest()!.time}`;
    return `${leg.day} · ${leg.scans.length} scans`;
  };
  return (
    <View style={{ height: props.height, overflow: "hidden" }}>
      <Button
        expanded={open()}
        onPress={() => props.parcel.toggle(props.index)}
        style={{
          height: HEAD,
          marginHorizontal: 8,
          paddingLeft: RAIL + NODE / 2 + 6,
          paddingRight: 12,
          borderRadius: 16,
          flexDirection: "row",
          alignItems: "center",
          gap: 8,
          ...QUICK,
        }}
        activeStyle={{ backgroundColor: "#eef0f5" }}
        focusVisibleStyle={FOCUS}
      >
        <View style={{ flex: 1, gap: 1 }}>
          <Text style={TITLE}>{leg.name}</Text>
          <Text style={{ ...NOTE, color: now() && !open() ? BLUE : GRAY }}>{note()}</Text>
        </View>
        <View style={{ rotate: open() ? "180deg" : "0deg", ...QUICK }}>
          <Icon name="down" size={20} color={GRAY} />
        </View>
      </Button>
      <View accessibilityElementsHidden={!open()} style={{ opacity: open() ? 1 : 0, ...QUICK }}>
        {leg.scans.map((scan, s) => {
          const index = props.parcel.firsts[props.index] + s;
          const latest = () => props.parcel.at() === index;
          const ahead = () => props.parcel.at() < index;
          return (
            <View
              accessible
              style={{
                height: STEP,
                paddingBottom: 12,
                paddingLeft: 8 + RAIL + NODE / 2 + 6,
                paddingRight: 22,
                flexDirection: "row",
                alignItems: "center",
                gap: 12,
              }}
            >
              <Text
                style={{
                  ...NOTE,
                  flex: 1,
                  fontSize: 14.5,
                  color: latest() ? BLUE : ahead() ? GRAY : INK,
                  fontWeight: latest() ? "600" : "400",
                  ...QUICK,
                }}
              >
                {scan.text}
              </Text>
              <Text style={{ ...NOTE, color: latest() ? BLUE : GRAY, ...QUICK }}>{ahead() ? `about ${scan.time}` : scan.time}</Text>
            </View>
          );
        })}
      </View>
    </View>
  );
}

function Way(props: { parcel: Parcel }) {
  const { parcel } = props;
  const place = () => layOut(parcel);
  const delivered = () => parcel.at() === parcel.total;
  const here = () => (delivered() ? place().door : place().marks[parcel.at()]);
  const stage = (leg: number): Stage => (delivered() || leg < parcel.now() ? "past" : leg === parcel.now() ? "now" : "ahead");
  return (
    <View>
      <View accessibilityElementsHidden style={{ position: "absolute", left: 0, top: 0, pointerEvents: "none" }}>
        <View
          style={{
            position: "absolute",
            left: RAIL - 1.5,
            top: HEAD / 2,
            width: 3,
            height: place().door - HEAD / 2,
            backgroundColor: LINE,
          }}
        />
        <View
          style={{ position: "absolute", left: RAIL - 1.5, top: HEAD / 2, width: 3, height: here() - HEAD / 2, backgroundColor: BLUE }}
        />
        {parcel.legs.flatMap((leg, i) =>
          leg.scans.map((_, s) => {
            const index = parcel.firsts[i] + s;
            const size = () => (parcel.open().includes(i) ? 9 : 3);
            return (
              <View
                style={{
                  position: "absolute",
                  left: RAIL - size() / 2,
                  top: place().marks[index] - size() / 2,
                  width: size(),
                  height: size(),
                  borderRadius: 5,
                  borderWidth: parcel.open().includes(i) ? 1.5 : 0,
                  borderColor: parcel.at() >= index ? BLUE : "#aab1c0",
                  backgroundColor: "#ffffff",
                  ...QUICK,
                }}
              />
            );
          }),
        )}
        {parcel.legs.map((leg, i) => (
          <Node icon={leg.icon} stage={stage(i)} top={place().tops[i]} />
        ))}
        <Node icon="door" stage={delivered() ? "past" : "ahead"} top={place().door - HEAD / 2} />
        {/* The parcel. */}
        <View
          style={{
            position: "absolute",
            left: RAIL - 13,
            top: here() - 13,
            width: 26,
            height: 26,
            borderRadius: 13,
            alignItems: "center",
            justifyContent: "center",
            backgroundColor: "rgba(47,79,208,0.16)",
            opacity: delivered() ? 0 : 1,
            ...QUICK,
          }}
        >
          <View
            style={{
              width: 14,
              height: 14,
              borderRadius: 7,
              borderWidth: 2.5,
              borderColor: "#ffffff",
              backgroundColor: BLUE,
              boxShadow: "0 1px 3px rgba(20,30,80,0.35)",
            }}
          />
        </View>
      </View>
      {parcel.legs.map((_, i) => (
        <LegRow parcel={parcel} index={i} height={place().heights[i]} />
      ))}
      <View accessible style={{ height: HEAD, marginLeft: 8 + RAIL + NODE / 2 + 6, justifyContent: "center", gap: 1 }}>
        <Text style={TITLE}>Your door</Text>
        <Text style={NOTE}>2nd floor, ring twice</Text>
      </View>
    </View>
  );
}

// ---------------------------------------------------------------------------------
// The screen

function Tracking(props: { legs: Leg[]; start: number }) {
  // Stands in for the carrier: half a second a scan, and one lost connection.
  let asked = 0;
  let scan: ReturnType<typeof setTimeout> | undefined;
  cleanup(() => clearTimeout(scan));
  const next = () =>
    new Promise<void>((done, fail) => {
      scan = setTimeout(() => (++asked === 3 ? fail(new Error("offline")) : done()), 500);
    });
  const parcel = createParcel(props.legs, props.start, next);
  const delivered = () => parcel.at() === parcel.total;
  const turn = createAnimatedValue(0);
  let turns = 0;
  const refresh = () => {
    if (parcel.refreshing() !== "busy" && !reduceMotion()) turn.timing(++turns * 360, { duration: 600, easing: Easing.out(Easing.cubic) });
    parcel.refresh();
  };
  const status = () => {
    if (parcel.refreshing() === "failed") return "No connection. This is the last we know.";
    if (delivered()) return "Handed to you";
    return `On time · ${parcel.latest()!.text}, ${parcel.latest()!.time}`;
  };
  return (
    <View style={{ flex: 1, backgroundColor: PAGE }}>
      <Scroll
        style={{ flex: 1 }}
        scrollbar={false}
        contentStyle={{
          alignItems: "center",
          paddingTop: safeArea().top + 24,
          paddingBottom: safeArea().bottom + 28,
          paddingHorizontal: 16,
        }}
      >
        <View style={{ width: "100%", maxWidth: COLUMN }}>
          <View style={{ flexDirection: "row", alignItems: "flex-start", paddingHorizontal: 6 }}>
            <View style={{ flex: 1 }}>
              <Text style={{ ...NOTE, fontSize: 14 }}>Oak side table, from the workshop</Text>
              <Text role="header" style={{ marginTop: 6, fontSize: 32, lineHeight: 38, fontWeight: "600", letterSpacing: -1, color: INK }}>
                {delivered() ? "Delivered" : "Tomorrow, 2 to 4 pm"}
              </Text>
              <Text
                style={{
                  ...NOTE,
                  fontSize: 14.5,
                  lineHeight: 21,
                  marginTop: 4,
                  numberOfLines: 2,
                  color: parcel.refreshing() === "failed" ? RUST : GRAY,
                }}
              >
                {status()}
              </Text>
            </View>
            <Button
              accessibilityLabel={parcel.refreshing() === "failed" ? "Try again" : "Refresh"}
              busy={parcel.refreshing() === "busy"}
              disabled={delivered()}
              onPress={refresh}
              hitSlop={4}
              style={{
                width: 40,
                height: 40,
                marginTop: -6,
                borderRadius: 20,
                alignItems: "center",
                justifyContent: "center",
                backgroundColor: "#ffffff",
                boxShadow: "0 1px 3px rgba(20,30,60,0.12)",
                ...QUICK,
              }}
              activeStyle={{ scale: 0.95 }}
              disabledStyle={{ opacity: 0 }}
              focusVisibleStyle={{ ...FOCUS, outlineOffset: 2 }}
            >
              <View style={{ rotate: turn }}>
                <Icon name="refresh" size={20} color={parcel.refreshing() === "failed" ? RUST : INK} />
              </View>
            </Button>
          </View>
          <View
            style={{
              marginTop: 20,
              paddingVertical: 8,
              borderRadius: 24,
              backgroundColor: "#ffffff",
              boxShadow: "0 1px 2px rgba(20,30,60,0.05)",
            }}
          >
            <Way parcel={parcel} />
          </View>
        </View>
      </Scroll>
    </View>
  );
}

setColorScheme("light");
mount(() => <Tracking legs={JOURNEY} start={11} />);
