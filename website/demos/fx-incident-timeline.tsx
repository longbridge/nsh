// Inspired by Rollback timeline by Sasha (@builtbysasha): https://www.inspora.design/posts/rollback-timeline
//
// An agent repairs a slow search, and a person on call follows it on a phone:
// what is wrong now, what the agent did, does and will do. It asks before the
// one step that deletes something, and can be paused at any moment. Opening a
// step shows what happened in it and marks its minutes on the chart.
//
// What to take: `StepRow`, `ResponseChart` and `Controls` show any incident
// with the same state. The one here is simulated: `createIncident` is the part
// to replace.
import {
  Canvas,
  type CanvasRenderingContext2D,
  cleanup,
  computed,
  effect,
  lifecycle,
  mount,
  reduceMotion,
  Scroll,
  setColorScheme,
  signal,
  Text,
  type TextStyle,
  untracked,
  View,
  type ViewRef,
  type ViewStyle,
  windowSize,
} from "nsh";
import { Button, Collapsible } from "nsh/base";

// ---------------------------------------------------------------------------
// The plan

type Step = {
  title: string;
  /** What it is called while it runs and once it is over. */
  doing: string;
  done: string;
  /** How long it takes, in seconds. */
  takes: number;
  /** Response time it leads to, in seconds. */
  leads?: number;
  /** What the person has to allow first. */
  ask?: { question: string; note: string; why: string };
  /** What went on, by how far the step had come. */
  log: { at: number; text: string; trouble?: boolean }[];
};

const NORMAL = 0.4;
const PLAN: Step[] = [
  {
    title: "Notice slow searches", doing: "Noticing", done: "Slow searches noticed", takes: 40, leads: 2.4,
    log: [{ at: 0, text: "Half of all searches took over 2 seconds" }, { at: 0.6, text: "Guests in every region were affected" }],
  },
  {
    title: "Find the cause", doing: "Finding the cause", done: "Cause found: index copy B", takes: 60, leads: 2.4,
    log: [{ at: 0, text: "Compared the three copies of the search index" }, { at: 0.7, text: "Copy B was damaged by the 09:30 import" }],
  },
  {
    title: "Move searches off copy B", doing: "Moving searches off copy B", done: "Searches moved off copy B", takes: 60, leads: 0.9,
    log: [{ at: 0, text: "Copies A and C take over, a quarter at a time" }, { at: 0.95, text: "All searches run on A and C" }],
  },
  {
    title: "Rebuild copy B", doing: "Rebuilding copy B", done: "Copy B rebuilt", takes: 180,
    ask: {
      question: "Delete the damaged index?",
      note: "Then copy B is rebuilt in 3 min. Keeping it takes 6 min and 40 GB more disk.",
      why: "The damaged index has to be deleted first, so the agent asks you.",
    },
    log: [
      { at: 0, text: "Allowed by you" },
      { at: 0.02, text: "Part 1 of 3 started" },
      { at: 0.34, text: "Part 2 stopped: the disk was full", trouble: true },
      { at: 0.44, text: "Old backups moved away, part 2 started again" },
      { at: 0.72, text: "Part 3 of 3 started" },
    ],
  },
  {
    title: "Bring copy B back", doing: "Bringing copy B back", done: "Copy B is back", takes: 60, leads: 0.27,
    log: [{ at: 0, text: "Copy B takes a tenth of all searches" }, { at: 0.5, text: "No errors, copy B takes its full third" }],
  },
  {
    title: "Watch for two minutes", doing: "Watching", done: "Stayed normal for two minutes", takes: 120, leads: 0.27,
    log: [{ at: 0, text: "Response time is under 0.4 seconds" }, { at: 0.98, text: "Nothing unusual" }],
  },
];

/** What the agent does instead of the fourth and fifth step when it may not delete the index. */
const OTHER_WAY: Step[] = [
  {
    title: "Make a new copy D", doing: "Making a new copy D", done: "New copy D made", takes: 360,
    log: [
      { at: 0, text: "Not allowed by you: the damaged index stays" },
      { at: 0.02, text: "Copy D takes 40 GB more disk and 3 min longer" },
      { at: 0.5, text: "Half of copy D is written" },
    ],
  },
  {
    title: "Bring copy D in",
    doing: "Bringing copy D in",
    done: "Copy D is in use",
    takes: 60,
    leads: 0.27,
    log: [
      { at: 0, text: "Copy D takes a tenth of all searches" },
      { at: 0.5, text: "No errors, copy D takes a full third" },
      { at: 0.95, text: "Copy B is out of use, its index is kept" },
    ],
  },
];

// ---------------------------------------------------------------------------
// The incident

type Mode = "working" | "asking" | "paused" | "fixed" | "closed";

const BEFORE = 240; // seconds of the chart before anything went wrong
const SAMPLE = 4;
/** The demo hurries while the agent works, and keeps real time while it waits. */
const HURRY = 20;
/** Milliseconds between two looks at the agent: the chart's end moves by less than a point in one. */
const TICK = 100;

const clock = (t: number) => {
  const m = 9 * 60 + 40 + Math.floor(t / 60);
  return `${String(Math.floor(m / 60)).padStart(2, "0")}:${String(m % 60).padStart(2, "0")}`;
};

function createIncident() {
  const plan = signal(PLAN);
  const now = signal(0);
  const index = signal(0);
  const part = signal(0); // of the step that runs, 0 to 1
  const mode = signal<Mode>("working");
  const spans = signal<{ from: number; to?: number }[]>([{ from: 0 }]);
  const closedAt = signal(0);
  // Response times, one every SAMPLE seconds.
  let curve: number[] = [];
  let level = 0.28;
  const wobble = (t: number) => 0.025 * Math.sin(t / 9) + 0.02 * Math.sin(t / 3.7 + 1);

  const advance = (seconds: number) => {
    const t = now() + seconds;
    if (mode() === "working") {
      const step = plan()[index()];
      if (step.leads !== undefined) level += (step.leads - level) * (1 - Math.exp(-seconds / 16));
      const p = part() + seconds / step.takes;
      if (p < 1) part.set(p);
      else {
        const all = [...spans().slice(0, -1), { ...spans()[index()], to: t }];
        if (index() === plan().length - 1) {
          part.set(1);
          mode.set("fixed");
          spans.set(all);
        } else {
          index.set(index() + 1);
          part.set(0);
          spans.set([...all, { from: t }]);
          if (plan()[index()].ask) mode.set("asking");
        }
      }
    }
    while (curve.length * SAMPLE - BEFORE <= t) curve.push(level * (1 + wobble(curve.length * SAMPLE)));
    now.set(t);
  };

  /** Everything as it was when the page is opened: the agent has found the cause. */
  const start = () => {
    curve = [];
    for (let i = 0; i <= BEFORE / SAMPLE; i++) curve.push(0.28 * (1 + wobble(i * SAMPLE)));
    level = 0.28;
    now.set(0);
    index.set(0);
    part.set(0);
    plan.set(PLAN);
    spans.set([{ from: 0 }]);
    mode.set("working");
    while (index() < 2) advance(2);
    run();
  };

  // When the agent last turned "Pause" into another button by itself. For a moment a
  // press is taken as meant for the button before, and must not allow or close anything.
  let turned = -Infinity;
  const tooSoon = () => performance.now() - turned < 600;
  let timer: ReturnType<typeof setInterval> | undefined;
  const run = () => {
    clearInterval(timer);
    if (lifecycle() === "background") return;
    if (mode() === "working") {
      timer = setInterval(() => {
        advance((HURRY * TICK) / 1000);
        if (mode() === "working") return;
        turned = performance.now();
        run();
      }, TICK);
    } else if (mode() === "asking" || mode() === "paused") timer = setInterval(() => advance(1), 1000);
  };
  cleanup(() => clearInterval(timer));
  start();
  // Nobody sees a hidden tab: the agent waits there.
  effect(() => {
    lifecycle();
    untracked(run);
  });

  const go = (to: Mode) => {
    if (tooSoon()) return;
    mode.set(to);
    run();
  };
  return {
    plan,
    now,
    index,
    part,
    mode,
    spans,
    closedAt,
    /** The curve up to now. Read `now` to follow it. */
    curve: () => curve,
    level: () => level * (1 + wobble(now() + BEFORE)),
    response: computed(() => (now(), Math.round(level * 10) / 10)),
    pause: () => go("paused"),
    resume: () => go("working"),
    answer: (allowed: boolean) => {
      if (tooSoon()) return;
      if (!allowed) plan.set([...PLAN.slice(0, 3), ...OTHER_WAY, PLAN[5]]);
      spans.set([...spans().slice(0, -1), { from: now() }]);
      go("working");
    },
    close: () => {
      if (tooSoon()) return;
      closedAt.set(now());
      go("closed");
    },
    reopen: () => go("fixed"),
    restart: start,
  };
}
type Incident = ReturnType<typeof createIncident>;

const minutes = (seconds: number) => {
  const m = Math.ceil(seconds / 60);
  return m <= 1 ? "1 min" : `${m} min`;
};

// ---------------------------------------------------------------------------
// Look

const PAPER = "#fbfbf9";
const TEXT = "#1d2324";
const MUTED = "#5e6769";
const HAIR = "#e3e5e2";
const RAIL = "#d5d9d7";
const SLOW = "#b0500f"; // slow, and trouble on the way
const WELL = "#0d6e60"; // normal again

const FOCUS: ViewStyle = { outlineWidth: 2, outlineColor: TEXT, outlineOffset: 2 };
const NOTE: TextStyle = { fontSize: 13.5, lineHeight: 19, color: MUTED };
const TIME: TextStyle = { ...NOTE, fontVariant: ["tabular-nums"] };
const REVEAL = { stiffness: 420, damping: 41 }; // about 250 ms, without passing its end

function Action(props: {
  label: string;
  kind?: "primary" | "plain";
  glyph?: "pause" | "play";
  fill?: boolean;
  testID?: string;
  ref?: (r: ViewRef) => void;
  onPress: () => void;
}) {
  const ink = () => (props.kind === "primary" ? "#ffffff" : TEXT);
  return (
    <Button
      ref={props.ref}
      testID={props.testID}
      onPress={props.onPress}
      class="active:scale-[0.97] transition duration-150 ease-out"
      focusVisibleStyle={FOCUS}
      style={{
        height: 44,
        flexGrow: props.fill ? 1 : 0,
        flexBasis: props.fill ? 0 : "auto",
        borderRadius: 12,
        paddingHorizontal: 18,
        flexDirection: "row",
        gap: 8,
        alignItems: "center",
        justifyContent: "center",
        backgroundColor: props.kind === "primary" ? TEXT : "#eceeeb",
      }}
    >
      <If when={props.glyph}>
        <Canvas
          style={{ width: 11, height: 12 }}
          draw={(cx) => {
            cx.fillStyle = ink();
            if (props.glyph === "pause") {
              cx.fillRect(1, 0.5, 3, 11);
              cx.fillRect(7, 0.5, 3, 11);
            } else {
              cx.beginPath();
              cx.moveTo(1.5, 0.5);
              cx.lineTo(11, 6);
              cx.lineTo(1.5, 11.5);
              cx.fill();
            }
          }}
        />
      </If>
      <Text style={{ fontSize: 15, lineHeight: 20, fontWeight: "600", color: ink() }}>{props.label}</Text>
    </Button>
  );
}

// ---------------------------------------------------------------------------
// Response time

const TOP = 2.8;
const CHART = 132;

function ResponseChart(props: { incident: Incident; step: number | null }) {
  const i = props.incident;
  const draw = (cx: CanvasRenderingContext2D, { width, height }: { width: number; height: number }) => {
    const now = i.now();
    const end = Math.max(780, now + 60);
    const x = (t: number) => ((t + BEFORE) / (end + BEFORE)) * width;
    const y = (v: number) => height - 1 - (v / TOP) * (height - 8);
    // The minutes of the step that is open.
    const span = props.step === null ? undefined : i.spans()[props.step];
    if (span) {
      const from = x(span.from), to = x(span.to ?? now);
      cx.fillStyle = "#e9ebe7";
      cx.beginPath();
      cx.roundRect(from, 0, Math.max(to - from, 3), height, 4);
      cx.fill();
    }
    cx.strokeStyle = RAIL;
    cx.lineWidth = 1;
    cx.setLineDash([3, 4]);
    cx.beginPath();
    cx.moveTo(0, y(NORMAL));
    cx.lineTo(width, y(NORMAL));
    cx.stroke();
    cx.setLineDash([]);

    // The samples, and the value at this moment as the last point.
    const curve = i.curve(), last = i.level();
    const line = () => {
      cx.beginPath();
      curve.forEach((v, n) => (n ? cx.lineTo(x(n * SAMPLE - BEFORE), y(v)) : cx.moveTo(x(-BEFORE), y(v))));
      cx.lineTo(x(now), y(last));
    };
    cx.lineWidth = 2;
    cx.lineJoin = "round";
    for (const [color, top, bottom] of [[SLOW, 0, y(NORMAL)], [WELL, y(NORMAL), height]] as const) {
      cx.save();
      cx.beginPath();
      cx.rect(0, top, width, bottom - top);
      cx.clip();
      cx.strokeStyle = color;
      line();
      cx.stroke();
      cx.restore();
    }
    cx.fillStyle = PAPER;
    cx.beginPath();
    cx.arc(x(now), y(last), 6, 0, Math.PI * 2);
    cx.fill();
    cx.fillStyle = last > NORMAL ? SLOW : WELL;
    cx.beginPath();
    cx.arc(x(now), y(last), 4, 0, Math.PI * 2);
    cx.fill();
  };
  return (
    <View>
      <Canvas
        accessibilityLabel={`Response time since ${clock(-BEFORE)}, now ${i.response().toFixed(1)} seconds`}
        style={{ height: CHART }}
        draw={draw}
      />
      <View style={{ flexDirection: "row", justifyContent: "space-between", marginTop: 6 }}>
        <Text style={TIME}>{clock(-BEFORE)}</Text>
        <Text style={NOTE}>Dashed line: normal, under 0.4 s</Text>
      </View>
    </View>
  );
}

function Health(props: { incident: Incident; step: number | null }) {
  const i = props.incident;
  const slow = () => i.response() > NORMAL;
  return (
    <View>
      <Text style={NOTE}>{i.mode() === "closed" ? `Incident 214, closed ${clock(i.closedAt())}` : "Incident 214, booking site"}</Text>
      <Text
        role="header"
        accessibilityLiveRegion="polite"
        style={{ marginTop: 2, fontSize: 25, lineHeight: 32, fontWeight: "700", letterSpacing: -0.4, color: TEXT }}
      >
        {slow() ? "Search is slow" : "Search is back to normal"}
      </Text>
      <View style={{ flexDirection: "row", alignItems: "baseline", gap: 8, marginTop: 10, marginBottom: 8 }}>
        <Text
          style={{
            fontSize: 34,
            lineHeight: 40,
            fontWeight: "600",
            letterSpacing: -0.8,
            fontVariant: ["tabular-nums"],
            color: slow() ? SLOW : WELL,
          }}
        >{`${i.response().toFixed(1)} s`}</Text>
        <Text style={NOTE}>per search</Text>
      </View>
      <ResponseChart incident={i} step={props.step} />
    </View>
  );
}

// ---------------------------------------------------------------------------
// The steps

type Stage = "done" | "now" | "next";

/** The mark of a step: a check, a ring around what runs, or an empty ring. */
function Mark(props: { stage: Stage; mode: Mode; trouble: boolean }) {
  return (
    <Canvas
      style={{ width: 22, height: 22 }}
      draw={(cx) => {
        const color = props.trouble ? SLOW : TEXT;
        cx.fillStyle = cx.strokeStyle = props.stage === "next" ? "#9aa3a2" : color;
        cx.lineWidth = 1.75;
        cx.lineCap = cx.lineJoin = "round";
        cx.beginPath();
        cx.arc(11, 11, props.stage === "done" ? 10 : 9, 0, Math.PI * 2);
        if (props.stage !== "done") {
          cx.stroke();
          if (props.stage === "next") return;
          if (props.mode === "paused") {
            cx.fillRect(7.6, 7, 2.4, 8);
            cx.fillRect(12, 7, 2.4, 8);
          } else {
            cx.beginPath();
            cx.arc(11, 11, 4.5, 0, Math.PI * 2);
            if (props.mode === "asking") cx.stroke();
            else cx.fill();
          }
          return;
        }
        cx.fill();
        cx.strokeStyle = "#ffffff";
        cx.beginPath();
        cx.moveTo(6.6, 11.4);
        cx.lineTo(9.7, 14.4);
        cx.lineTo(15.4, 8);
        cx.stroke();
      }}
    />
  );
}

/** The question with its two answers, side by side or sharing a phone's width. */
function Question(props: { incident: Incident; ask: NonNullable<Step["ask"]>; fill?: boolean; leave?: () => void; onAnswer: () => void }) {
  const answer = (allowed: boolean) => {
    props.leave?.(); // before it folds away with the keyboard focus inside
    props.incident.answer(allowed);
    if (props.incident.mode() === "working") props.onAnswer();
  };
  return (
    <View style={{ gap: 12 }}>
      <View accessibilityLiveRegion="polite">
        <Text style={{ fontSize: 15, lineHeight: 21, fontWeight: "600", color: TEXT }}>{props.ask.question}</Text>
        <Text style={NOTE}>{props.ask.note}</Text>
      </View>
      <View style={{ flexDirection: "row", gap: 8 }}>
        <Action label="Don't allow" fill={props.fill} onPress={() => answer(false)} />
        <Action label="Allow" testID="allow" kind="primary" fill={props.fill} onPress={() => answer(true)} />
      </View>
    </View>
  );
}

function StepRow(props: { incident: Incident; at: number; open: boolean; asks: boolean; onToggle: () => void; onAnswer: () => void }) {
  const i = props.incident;
  const step = () => i.plan()[props.at];
  const over = () => i.mode() === "fixed" || i.mode() === "closed";
  const stage = (): Stage => (props.at < i.index() || over() ? "done" : props.at === i.index() ? "now" : "next");
  const far = () => (stage() === "done" ? 1 : stage() === "now" ? i.part() : 0);
  const log = () => (stage() === "next" || (stage() === "now" && i.mode() === "asking") ? [] : step().log.filter((l) => l.at <= far()));
  const latest = () => log()[log().length - 1];
  const title = () => (stage() === "done" ? step().done : stage() === "now" && i.mode() === "working" ? step().doing : step().title);
  const note = () => {
    if (stage() !== "now") return "";
    if (i.mode() === "asking") return "Waiting for you";
    if (i.mode() === "paused") return "Paused by you";
    return props.open ? "" : (latest()?.text ?? ""); // open, it is the last line below
  };
  const time = () =>
    stage() === "next"
      ? minutes(step().takes)
      : stage() === "now"
        ? i.mode() === "asking"
          ? minutes(step().takes)
          : `${minutes(step().takes * (1 - i.part()))} left`
        : clock(i.spans()[props.at].from);
  const trouble = () => stage() === "now" && i.mode() === "working" && !!latest()?.trouble;
  const from = () => i.spans()[props.at]?.from ?? 0;
  let row: ViewRef | undefined;

  return (
    <View>
      <If when={props.at < PLAN.length - 1}>
        <View style={{ position: "absolute", left: 10, top: 37, bottom: -11, width: 2, backgroundColor: RAIL }}>
          <View style={{ flex: 1, backgroundColor: TEXT, transformOrigin: "top", transform: [{ scaleY: far() }] }} />
        </View>
      </If>
      <Collapsible
        open={props.open}
        reveal={!reduceMotion()}
        revealSpring={REVEAL}
        content={
          <View style={{ paddingLeft: 34, paddingBottom: 12, gap: 6 }}>
            <If when={log().length} else={<Text style={NOTE}>{step().ask?.why ?? "Starts when the steps above are over."}</Text>}>
              <Each of={log()}>
                {(l) => (
                  <View style={{ flexDirection: "row", gap: 10 }}>
                    <Text style={{ ...TIME, width: 38 }}>{clock(from() + l().at * step().takes)}</Text>
                    <Text style={{ ...NOTE, flex: 1, color: l().trouble ? SLOW : TEXT }}>{l().text}</Text>
                  </View>
                )}
              </Each>
            </If>
          </View>
        }
      >
        <Button
          ref={(r) => (row = r)}
          accessibilityLabel={`${title()}, ${stage() === "done" ? `done, ${time()}` : stage() === "now" ? `now, ${note()}` : `later, takes ${time()}`}`}
          accessibilityState={{ expanded: props.open }}
          onPress={props.onToggle}
          class="active:opacity-60"
          focusVisibleStyle={{ ...FOCUS, outlineOffset: -2 }}
          style={{
            minHeight: 48,
            marginHorizontal: -10,
            paddingHorizontal: 10,
            paddingVertical: 12,
            borderRadius: 10,
            flexDirection: "row",
            gap: 12,
            alignItems: "flex-start",
          }}
        >
          <Mark stage={stage()} mode={i.mode()} trouble={trouble()} />
          <View style={{ flex: 1 }}>
            <Text
              style={{
                fontSize: 15,
                lineHeight: 22,
                fontWeight: stage() === "now" ? "600" : "500",
                color: stage() === "next" ? MUTED : TEXT,
              }}
            >
              {title()}
            </Text>
            <If when={note()}>
              <Text accessibilityLiveRegion="polite" style={{ ...NOTE, color: trouble() ? SLOW : MUTED }}>{note()}</Text>
            </If>
          </View>
          <Text style={{ ...TIME, lineHeight: 22 }}>{time()}</Text>
          <Canvas
            style={{
              width: 12,
              height: 22,
              transform: [{ rotate: props.open ? "180deg" : "0deg" }],
              transitionProperty: "transform",
              transitionDuration: 180,
            }}
            draw={(cx) => {
              cx.strokeStyle = "#7c8584";
              cx.lineWidth = 1.6;
              cx.lineCap = cx.lineJoin = "round";
              cx.beginPath();
              cx.moveTo(2, 9.2);
              cx.lineTo(6, 13);
              cx.lineTo(10, 9.2);
              cx.stroke();
            }}
          />
        </Button>
      </Collapsible>
      {/* On a wide window the question stands under the step that waits for it. */}
      <Collapsible
        open={props.asks && stage() === "now" && i.mode() === "asking"}
        reveal={!reduceMotion()}
        revealSpring={REVEAL}
        content={
          <If when={PLAN[props.at].ask}>
            {(ask) => (
              <View style={{ paddingLeft: 34, paddingTop: 4, paddingBottom: 16 }}>
                <Question incident={i} ask={ask()} leave={() => row?.focus()} onAnswer={props.onAnswer} />
              </View>
            )}
          </If>
        }
      />
    </View>
  );
}

// ---------------------------------------------------------------------------
// What the person can do

function Controls(props: { incident: Incident; wide: boolean; main: (r: ViewRef) => void; onAnswer: () => void }) {
  const i = props.incident;
  const words = (): [string, string] => {
    switch (i.mode()) {
      case "working": return ["The agent is working", `Step ${i.index() + 1} of ${i.plan().length}`];
      case "asking": return ["The agent is waiting", "It needs your answer to go on"];
      case "paused": return ["The agent is paused", "Nothing changes until you resume"];
      case "fixed": return ["The agent is finished", `Fixed in ${minutes(i.now())}`];
      case "closed": return ["Incident closed", `Fixed in ${minutes(i.closedAt())}`];
    }
  };
  return (
    <If
      when={i.mode() === "asking" && !props.wide}
      else={
        <View style={{ minHeight: 76, flexDirection: "row", alignItems: "center", justifyContent: "space-between", gap: 12 }}>
          <View accessibilityLiveRegion="polite" style={{ flexShrink: 1 }}>
            <Text style={{ fontSize: 15, lineHeight: 21, fontWeight: "600", color: TEXT }}>{words()[0]}</Text>
            <Text style={NOTE}>{words()[1]}</Text>
          </View>
          <If when={i.mode() !== "asking"}>
            <View style={{ flexDirection: "row", gap: 8 }}>
              <If when={i.mode() === "closed"}>
                <Action label="Reopen" onPress={i.reopen} />
              </If>
              <Action
                ref={props.main}
                kind={i.mode() === "working" || i.mode() === "closed" ? "plain" : "primary"}
                glyph={i.mode() === "working" ? "pause" : i.mode() === "paused" ? "play" : undefined}
                label={{ working: "Pause", asking: "", paused: "Resume", fixed: "Close incident", closed: "Replay" }[i.mode()]}
                onPress={() => ({ working: i.pause, asking: () => {}, paused: i.resume, fixed: i.close, closed: i.restart })[i.mode()]()}
              />
            </View>
          </If>
        </View>
      }
    >
      <View style={{ paddingVertical: 14 }}>
        <Question incident={i} ask={PLAN[3].ask!} fill onAnswer={props.onAnswer} />
      </View>
    </If>
  );
}

function App() {
  setColorScheme("light");
  const incident = createIncident();
  const open = signal<number | null>(null);
  const wide = () => windowSize().width >= 860;
  const column = () => Math.min(windowSize().width, wide() ? 940 : 520) - 40;
  // In the middle of a wide window, measured with every step closed, so that opening
  // one moves nothing above it.
  const above = () => (wide() ? Math.max(40, (windowSize().height - 440) / 2) : 24);
  let main: ViewRef | undefined;
  // An answered question goes away: the keyboard focus moves on to the agent's button.
  const answered = () => requestAnimationFrame(() => main?.focus());
  const controls = () => <Controls incident={incident} wide={wide()} main={(r) => (main = r)} onAnswer={answered} />;
  return (
    <View style={{ height: windowSize().height, backgroundColor: PAPER }}>
      <Scroll style={{ flex: 1 }}>
        <View
          style={{
            width: column(),
            alignSelf: "center",
            paddingTop: above(),
            paddingBottom: 20,
            flexDirection: wide() ? "row" : "column",
            gap: wide() ? 64 : 14,
          }}
        >
          <View style={wide() ? { flex: 1 } : undefined}>
            <Health incident={incident} step={open()} />
            <If when={wide()}>
              <View style={{ marginTop: 20, borderTopWidth: 1, borderColor: HAIR }}>{controls()}</View>
            </If>
          </View>
          <View style={wide() ? { flex: 1 } : undefined}>
            <Each of={PLAN}>
              {(_, at) => (
                <StepRow
                  incident={incident}
                  at={at()}
                  open={open() === at()}
                  asks={wide()}
                  onToggle={() => open.set(open() === at() ? null : at())}
                  onAnswer={answered}
                />
              )}
            </Each>
          </View>
        </View>
      </Scroll>
      <If when={!wide()}>
        <View style={{ borderTopWidth: 1, borderColor: HAIR, backgroundColor: "#ffffff", alignItems: "center" }}>
          <View style={{ width: column() }}>{controls()}</View>
        </View>
      </If>
    </View>
  );
}

mount(App);
