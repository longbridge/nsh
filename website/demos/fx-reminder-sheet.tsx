// Inspired by Overdue invoices sheet that sends reminders by Divan Raj: https://kitesmotion.com/a/overdue-invoices-sheet-that-sends-reminders-466336
//
// Who is coming on Saturday, and one button that asks those who have not answered. The button never leaves its place:
// it opens into the message, closes into a line that says it is done and can take it back, and ends as a note of when
// they were last asked.
//
// What to take: `createReminder` is that sequence; `ReminderBar` shows it, one size after another.
import {
  announce,
  Canvas,
  cleanup,
  createAnimatedValue,
  Image,
  LayoutAnimation,
  type LayoutAnimationConfig,
  mount,
  reduceMotion,
  safeArea,
  Scroll,
  setColorScheme,
  signal,
  Text,
  type TextStyle,
  View,
  type ViewRef,
  type ViewStyle,
} from "nsh";
import { Button, Checkbox, Input } from "nsh/base";

// ---------------------------------------------------------------------------------
// Data

interface Player {
  id: string;
  name: string;
  /** What we know of somebody who has not answered. */
  seen?: string;
}
const player = (name: string, seen?: string): Player => ({ id: name, name, seen });
const COMING = [
  "Ana Reis",
  "Ben Okafor",
  "Carla Moss",
  "Dario Lind",
  "Emre Kaya",
  "Freya Holm",
  "Goran Ilic",
  "Hana Sato",
  "Ivo Marek",
].map((n) => player(n));
const AWAY = ["Lena Voss", "Omar Haddad"].map((n) => player(n));
const SILENT = [
  player("Jonas Berg", "Seen yesterday"),
  player("Kira Novak", "Not opened yet"),
  player("Mateo Silva", "Seen on Monday"),
  player("Nora Quinn", "Not opened yet"),
];

const initials = (name: string) =>
  name
    .split(" ")
    .map((w) => w[0])
    .join("");

// ---------------------------------------------------------------------------------
// State

type Step = "rest" | "write" | "held" | "sending" | "failed";
/** How long a reminder waits before it really goes out, so taking it back is true. */
const HOLD = 6000;

/** `send` delivers the message and answers with the ids it could not reach. */
function createReminder(people: Player[], send: (ids: string[], message: string) => Promise<string[]>) {
  const step = signal<Step>("rest");
  const chosen = signal(people.map((p) => p.id));
  const message = signal("Hi! Are you in for Saturday, 10:30? A yes or no is enough.");
  const asked = signal<Record<string, string>>({});
  const unreached = signal<string[]>([]);
  let timer: ReturnType<typeof setTimeout> | undefined;
  cleanup(() => clearTimeout(timer));

  const go = (next: Step) => {
    if (!reduceMotion()) LayoutAnimation.configureNext(RESIZE);
    step.set(next);
  };
  const deliver = async (ids: string[]) => {
    go("sending");
    const failed = await send(ids, message()).catch(() => ids);
    const now = new Date();
    const time = `${now.getHours()}:${String(now.getMinutes()).padStart(2, "0")}`;
    asked.set({ ...asked(), ...Object.fromEntries(ids.filter((id) => !failed.includes(id)).map((id) => [id, time])) });
    unreached.set(failed);
    go(failed.length ? "failed" : "rest");
    if (failed.length) announce(`Could not reach ${failed.join(", ")}`);
  };
  return {
    people,
    step,
    chosen,
    message,
    asked,
    unreached,
    toggle: (id: string) => chosen.set(chosen().includes(id) ? chosen().filter((c) => c !== id) : [...chosen(), id]),
    write: () => go("write"),
    cancel: () => go("rest"),
    submit() {
      if (step() !== "write" || !chosen().length || !message().trim()) return;
      go("held");
      announce(`Reminder sent to ${chosen().length}`);
      timer = setTimeout(() => deliver(chosen()), HOLD);
    },
    /** Back to the message, with everything as it was. */
    undo() {
      clearTimeout(timer);
      go("write");
    },
    retry: () => deliver(unreached()),
  };
}
type Reminder = ReturnType<typeof createReminder>;

// ---------------------------------------------------------------------------------
// Look

const INK = "#26211a";
const GRAY = "#6e6557";
const PAGE = "#f7f4ec";
const LINE = "#ece6d8";
const SAND = "#efe8d9";
const OCHRE = "#8a5300";
const RUST = "#a93a16";
const COLUMN = 480;

/** Settles in about 280 ms and never passes its size. */
const RESIZE: LayoutAnimationConfig = {
  duration: 280,
  create: { type: "easeOut", property: "opacity", duration: 180, delay: 60 },
  update: { type: "spring", stiffness: 420, damping: 41, mass: 1 },
  delete: { type: "easeOut", property: "opacity", duration: 80 },
};

const FOCUS: ViewStyle = { outlineWidth: 2, outlineColor: OCHRE, outlineOffset: 2 };
const QUICK: ViewStyle = {
  transitionProperty: "colors, opacity, transform",
  transitionDuration: 180,
  transitionTimingFunction: "ease-out",
};
const TITLE: TextStyle = { fontSize: 16, lineHeight: 22, fontWeight: "500", letterSpacing: -0.1, color: INK, numberOfLines: 1 };
const NOTE: TextStyle = { fontSize: 13.5, lineHeight: 19, color: GRAY, numberOfLines: 1, fontVariant: ["tabular-nums"] };
const STRONG: TextStyle = { fontSize: 16, lineHeight: 21, fontWeight: "600", letterSpacing: -0.2 };

const CHECK = `data:image/svg+xml,${encodeURIComponent('<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24"><path d="m6 12.5 4 4L18.5 8" fill="none" stroke="#000" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round"/></svg>')}`;

function Check(props: { size: number; color: string }) {
  return <Image src={CHECK} fadeDuration={0} style={{ width: props.size, height: props.size, tintColor: props.color }} />;
}

function Badge(props: { name: string; size: number; quiet?: boolean }) {
  return (
    <View
      style={{
        width: props.size,
        height: props.size,
        borderRadius: props.size / 2,
        alignItems: "center",
        justifyContent: "center",
        backgroundColor: props.quiet ? "#f0ece3" : "#f3e3c4",
      }}
    >
      <Text style={{ fontSize: props.size * 0.34, lineHeight: props.size * 0.5, fontWeight: "600", color: props.quiet ? GRAY : "#6b4100" }}>
        {initials(props.name)}
      </Text>
    </View>
  );
}

// ---------------------------------------------------------------------------------
// The reminder

/** The time left to take it back, as a ring that empties. */
function HoldRing() {
  const left = createAnimatedValue(1);
  left.timing(0, { duration: HOLD, easing: "linear" });
  return (
    <Canvas
      accessibilityElementsHidden
      style={{ width: 20, height: 20 }}
      draw={(cx) => {
        cx.lineWidth = 2.5;
        cx.lineCap = "round";
        cx.strokeStyle = "#dccfb4";
        cx.beginPath();
        cx.arc(10, 10, 8, 0, Math.PI * 2);
        cx.stroke();
        cx.strokeStyle = OCHRE;
        cx.beginPath();
        cx.arc(10, 10, 8, -Math.PI / 2, left.mul(Math.PI * 2).sub(Math.PI / 2));
        cx.stroke();
      }}
    />
  );
}

function ReminderBar(props: { reminder: Reminder; onNext: (view: ViewRef) => void; follow: (action: () => void) => () => void }) {
  const r = props.reminder;
  const again = () => Object.keys(r.asked()).length > 0;
  const { follow } = props;
  const dark = () => r.step() === "rest" && !again();
  return (
    <View
      style={{
        margin: 12,
        borderRadius: 26,
        overflow: "hidden",
        backgroundColor: dark() ? INK : r.step() === "failed" ? "#fbeae2" : SAND,
        ...QUICK,
        transitionDuration: 90,
      }}
    >
      <If when={r.step() === "rest"}>
        <Button
          ref={(v) => props.onNext(v)}
          onPress={follow(r.write)}
          style={{ height: 52, alignItems: "center", justifyContent: "center", borderRadius: 26 }}
          activeStyle={{ opacity: 0.7 }}
          focusVisibleStyle={{ ...FOCUS, outlineColor: dark() ? "#ffffff" : OCHRE, outlineOffset: -5 }}
        >
          <Text style={{ ...STRONG, color: dark() ? "#ffffff" : INK }}>
            {again() ? "Ask again" : `Ask the ${r.people.length} who have not answered`}
          </Text>
        </Button>
      </If>
      <If when={r.step() === "write"}>
        <View style={{ padding: 12, gap: 10 }}>
          <Input
            accessibilityLabel="Message"
            multiline
            value={r.message()}
            onChange={(e) => r.message.set(e.value)}
            onKeyPress={(e) => e.key === "Escape" && follow(r.cancel)()}
            style={{
              height: 84,
              paddingHorizontal: 14,
              paddingVertical: 11,
              borderRadius: 16,
              backgroundColor: "#ffffff",
              fontSize: 16,
              lineHeight: 22,
              color: INK,
            }}
            focusVisibleStyle={{ ...FOCUS, outlineOffset: -2 }}
          />
          <View style={{ flexDirection: "row", gap: 8 }}>
            <Button
              onPress={follow(r.cancel)}
              style={{ height: 46, paddingHorizontal: 20, borderRadius: 23, justifyContent: "center", ...QUICK }}
              activeStyle={{ backgroundColor: "#e4dac6" }}
              focusVisibleStyle={{ ...FOCUS, outlineOffset: -2 }}
            >
              <Text style={{ ...STRONG, fontWeight: "500", color: INK }}>Cancel</Text>
            </Button>
            <Button
              ref={(v) => props.onNext(v)}
              disabled={!r.chosen().length || !r.message().trim()}
              onPress={follow(r.submit)}
              style={{
                flex: 1,
                height: 46,
                borderRadius: 23,
                alignItems: "center",
                justifyContent: "center",
                backgroundColor: INK,
                ...QUICK,
              }}
              activeStyle={{ scale: 0.97 }}
              disabledStyle={{ backgroundColor: "#80786a" }}
              focusVisibleStyle={FOCUS}
            >
              <Text style={{ ...STRONG, color: "#ffffff", fontVariant: ["tabular-nums"] }}>
                {r.chosen().length ? `Send to ${r.chosen().length}` : "Choose somebody"}
              </Text>
            </Button>
          </View>
        </View>
      </If>
      <If when={r.step() === "held"}>
        <View style={{ height: 52, flexDirection: "row", alignItems: "center", paddingLeft: 16, paddingRight: 6, gap: 8 }}>
          <Check size={20} color={OCHRE} />
          <Text style={{ ...TITLE, flex: 1 }}>Reminder sent to {r.chosen().length}</Text>
          <Button
            ref={(v) => props.onNext(v)}
            onPress={follow(r.undo)}
            style={{
              height: 40,
              paddingLeft: 12,
              paddingRight: 14,
              borderRadius: 20,
              flexDirection: "row",
              alignItems: "center",
              gap: 8,
              ...QUICK,
            }}
            activeStyle={{ backgroundColor: "#e4dac6" }}
            focusVisibleStyle={{ ...FOCUS, outlineOffset: -2 }}
          >
            <HoldRing />
            <Text style={{ ...STRONG, color: OCHRE }}>Undo</Text>
          </Button>
        </View>
      </If>
      <If when={r.step() === "sending"}>
        <View style={{ height: 52, flexDirection: "row", alignItems: "center", paddingHorizontal: 16, gap: 8 }}>
          <Check size={20} color={OCHRE} />
          <Text style={{ ...TITLE, flex: 1 }}>Reminder sent</Text>
        </View>
      </If>
      <If when={r.step() === "failed"}>
        <View style={{ height: 52, flexDirection: "row", alignItems: "center", paddingLeft: 16, paddingRight: 6, gap: 8 }}>
          <Text style={{ ...TITLE, flex: 1, color: RUST }}>
            {r.unreached().length === 1 ? `${r.unreached()[0].split(" ")[0]} did not get it` : `${r.unreached().length} did not get it`}
          </Text>
          <Button
            ref={(v) => props.onNext(v)}
            onPress={r.retry}
            style={{ height: 40, paddingHorizontal: 14, borderRadius: 20, justifyContent: "center", ...QUICK }}
            activeStyle={{ backgroundColor: "#f3d6c8" }}
            focusVisibleStyle={{ ...FOCUS, outlineOffset: -2 }}
          >
            <Text style={{ ...STRONG, color: RUST }}>Try again</Text>
          </Button>
        </View>
      </If>
    </View>
  );
}

/** Somebody who has not answered; while a message is written, whether they get it. */
function SilentRow(props: { player: Player; reminder: Reminder; first: boolean }) {
  const { player: p, reminder: r } = props;
  const writing = () => r.step() === "write";
  const chosen = () => r.chosen().includes(p.id);
  const note = () => {
    if (r.step() === "held" && chosen()) return "Asked just now";
    if (r.step() === "failed" && r.unreached().includes(p.id)) return "Not delivered";
    return r.asked()[p.id] ? `Asked at ${r.asked()[p.id]}` : p.seen!;
  };
  return (
    <View style={{ paddingHorizontal: 16 }}>
      <View style={{ height: props.first ? 0 : 1, marginLeft: 52, backgroundColor: LINE }} />
      <Checkbox
        checked={chosen()}
        disabled={!writing()}
        onChange={() => r.toggle(p.id)}
        accessibilityLabel={`${p.name}, ${note()}`}
        style={{ height: 60, flexDirection: "row", alignItems: "center", gap: 12, borderRadius: 12 }}
        activeStyle={{ opacity: 0.6 }}
        focusVisibleStyle={{ ...FOCUS, outlineOffset: -2 }}
      >
        <Badge name={p.name} size={40} />
        <View style={{ flex: 1 }}>
          <Text style={TITLE}>{p.name}</Text>
          <Text style={{ ...NOTE, color: note() === "Not delivered" ? RUST : GRAY }}>{note()}</Text>
        </View>
        <View
          style={{
            width: 26,
            height: 26,
            borderRadius: 13,
            borderWidth: 1.5,
            alignItems: "center",
            justifyContent: "center",
            borderColor: chosen() ? INK : "#b5ab98",
            backgroundColor: chosen() ? INK : "#ffffff",
            opacity: writing() ? 1 : 0,
            scale: writing() ? 1 : 0.9,
            ...QUICK,
          }}
        >
          <Check size={17} color={chosen() ? "#ffffff" : "#ffffff00"} />
        </View>
      </Checkbox>
    </View>
  );
}

// ---------------------------------------------------------------------------------
// The match

function Answered(props: { title: string; people: Player[]; quiet?: boolean }) {
  return (
    <View
      accessible
      accessibilityLabel={`${props.title}: ${props.people.map((p) => p.name).join(", ")}`}
      style={{ flexDirection: "row", gap: 12, paddingVertical: 12 }}
    >
      <Text style={{ ...NOTE, width: 74, lineHeight: 34 }}>
        {props.title} {props.people.length}
      </Text>
      <View style={{ flex: 1, flexDirection: "row", flexWrap: "wrap", gap: 6 }}>
        {props.people.map((p) => (
          <Badge name={p.name} size={34} quiet={props.quiet} />
        ))}
      </View>
    </View>
  );
}

function Match(props: { silent: Player[] }) {
  // Stands in for the network; the first time, one phone cannot be reached.
  let sent = 0;
  let sending: ReturnType<typeof setTimeout> | undefined;
  let focusing: ReturnType<typeof setTimeout> | undefined;
  cleanup(() => {
    clearTimeout(sending);
    clearTimeout(focusing);
  });
  const reminder = createReminder(
    props.silent,
    (ids) =>
      new Promise((done) => {
        sending = setTimeout(() => done(sent++ === 0 && ids.length > 1 ? [ids[1]] : []), 500);
      }),
  );
  let next: ViewRef | undefined;
  /** The keyboard's focus goes on to what follows, in the size the bar has now. */
  const follow = (action: () => void) => () => {
    action();
    focusing = setTimeout(() => next?.focus(), 0);
  };
  const writing = () => reminder.step() === "write";
  return (
    <View style={{ flex: 1, backgroundColor: PAGE }}>
      <Scroll
        style={{ flex: 1 }}
        scrollbar={false}
        keyboardShouldPersistTaps="handled"
        contentStyle={{
          alignItems: "center",
          paddingHorizontal: 16,
          paddingTop: safeArea().top + 28,
          paddingBottom: safeArea().bottom + 28,
        }}
      >
        <View style={{ width: "100%", maxWidth: COLUMN }}>
          <View style={{ paddingHorizontal: 6 }}>
            <Text style={{ ...NOTE, fontSize: 14 }}>Saturday, 10:30 · North field</Text>
            <Text role="header" style={{ marginTop: 2, fontSize: 30, lineHeight: 38, fontWeight: "600", letterSpacing: -0.9, color: INK }}>
              Match day
            </Text>
            <View style={{ marginTop: 10 }}>
              <Answered title="Coming" people={COMING} />
              <View style={{ height: 1, backgroundColor: LINE }} />
              <Answered title="Away" people={AWAY} quiet />
            </View>
          </View>
          <If when={props.silent.length > 0}>
            <View
              captureKeys={writing() ? ["escape"] : "none"}
              onKeyDown={(e) => e.key === "Escape" && writing() && follow(reminder.cancel)()}
              style={{ marginTop: 14, borderRadius: 26, backgroundColor: "#ffffff", boxShadow: "0 1px 2px rgba(70,50,10,0.06)" }}
            >
              <Text role="header" style={{ ...NOTE, fontWeight: "500", paddingHorizontal: 18, paddingTop: 16, paddingBottom: 4 }}>
                No answer yet · {props.silent.length}
              </Text>
              {props.silent.map((p, i) => (
                <SilentRow player={p} reminder={reminder} first={i === 0} />
              ))}
              <ReminderBar reminder={reminder} onNext={(view) => (next = view)} follow={follow} />
            </View>
          </If>
        </View>
      </Scroll>
    </View>
  );
}

setColorScheme("light");
mount(() => <Match silent={SILENT} />);
