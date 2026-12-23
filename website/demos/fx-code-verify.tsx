// Inspired by One-time code input from typo to verified by Yanis Lebzar: https://kitesmotion.com/a/one-time-code-input-from-typo-to-verified-738364
//
// Parcels are handed over against a code of four digits. One lens moves over
// the strip: it shows where the next digit goes, reads the code while it is
// checked, takes a wrong one away and opens when it is right.
//
// What to take: `CodeStrip` is the whole field: give it the value, the length
// and a state, and it says when the code is complete. `Handover` shows it in
// use.
import {
  announce,
  cleanup,
  createAnimatedValue,
  effect,
  Image,
  type JSX,
  mount,
  reduceMotion,
  Scroll,
  setColorScheme,
  signal,
  Text,
  untracked,
  View,
  type ViewRef,
  windowSize,
} from "nsh";
import { Button, Input } from "nsh/base";

const INK = "#16222e";
const MUTED = "#566473";
const TRACK = "#e4e9ed";
const RED = "#a92a1f";
const GREEN = "#0b6b58";

/** A style change that plays, or lands at once for those who asked for less motion. */
const change = (what: string, duration: number, delay = 0) => ({
  transitionProperty: what,
  transitionDuration: reduceMotion() ? 0 : duration,
  transitionDelay: reduceMotion() ? 0 : delay,
  transitionTimingFunction: "cubic-bezier(0.2, 0.7, 0.2, 1)" as const,
});

// The code: one strip and one lens on it. The lens shows where the next digit
// goes, looks the code over while it is checked, takes a wrong one away, and
// opens over the whole strip when the code is right.

interface Focusable {
  focus(): void;
}

export type CodeState = "editing" | "checking" | "wrong" | "right";

export interface CodeStripProps {
  /** The digits so far. Empty it when the code turns out wrong. */
  value: string;
  length: number;
  state: CodeState;
  disabled?: boolean;
  /** What screen readers call the field. */
  label: string;
  /** What the strip says once the code is right. */
  done: string;
  onChange: (value: string) => void;
  onComplete: (value: string) => void;
  onFocusChange?: (focused: boolean) => void;
  ref?: (field: Focusable) => void;
}

const STRIP = { height: 76, radius: 18, inset: 5 };
/** How long a wrong code stands before the lens takes it away. */
const HOLD = 480;
const WIPE = 45;

interface Place {
  /** Stays after the digit is gone, so that it can fade. */
  digit: string;
  shown: boolean;
  wrong: boolean;
}

/** A check mark, white. */
const CHECK = `data:image/svg+xml,${encodeURIComponent(
  '<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20" viewBox="0 0 20 20"><path d="M4.5 10.5 8.5 14 15.5 6" fill="none" stroke="#000" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round"/></svg>',
)}`;

export function CodeStrip(props: CodeStripProps) {
  const last = props.length - 1;
  const indexes = Array.from({ length: props.length }, (_, i) => i);
  const places = indexes.map((i) => signal<Place>({ digit: props.value[i] ?? "", shown: i < props.value.length, wrong: false }));
  const width = signal(0);
  const focused = signal(false);
  const refused = signal(false);
  /** Where the lens stood when the answer came: it opens from there. */
  const from = signal(0);
  const cover = signal<"away" | "open" | "closing">("away");
  const lens = createAnimatedValue(0);
  const shake = createAnimatedValue(0);

  const step = () => width() / props.length;

  let timers: ReturnType<typeof setTimeout>[] = [];
  const later = (ms: number, run: () => void) => timers.push(setTimeout(run, ms));
  const stopTimers = () => {
    timers.forEach(clearTimeout);
    timers = [];
  };
  cleanup(stopTimers);

  const moveLens = (i: number) => {
    if (reduceMotion()) lens.set(i * step());
    else lens.spring(i * step(), { stiffness: 1200, damping: 66 });
  };

  /** Goes over the digits and back until the answer is there. */
  const look = async () => {
    // A quick answer needs no show.
    let delay = 160;
    let to = 0;
    while (props.state === "checking") {
      const { finished } = await lens.timing(to * step(), { duration: 420, delay, easing: "easeInOut" });
      if (!finished) return;
      to = last - to;
      delay = 40;
    }
  };

  const open = async () => {
    const { value } = await lens.stop();
    from.set(value);
    // The cover stands on the lens for a moment before it opens.
    later(16, () => props.state === "right" && cover.set("open"));
    later(320, () => places.forEach((place) => place.set({ ...place(), shown: false })));
  };

  /** Back into the lens, at the first place. */
  const close = () => {
    from.set(0);
    lens.set(0);
    places.forEach((place) => place.set({ digit: "", shown: false, wrong: false }));
    cover.set("closing");
    later(120, () => cover.set("away"));
  };

  const refuse = () => {
    refused.set(true);
    places.forEach((place) => place.set({ ...place(), wrong: true }));
    moveLens(last);
    if (!reduceMotion())
      shake.keyframes(
        [{ offset: 0.2, value: -5 }, { offset: 0.5, value: 4 }, { offset: 0.78, value: -1.5 }, { offset: 1, value: 0 }],
        { duration: 260, easing: "easeInOut" },
      );
    indexes.forEach((n) =>
      later(HOLD + (reduceMotion() ? 0 : n * WIPE), () => {
        refused.set(false);
        moveLens(last - n);
      }),
    );
    // Each digit goes as the lens comes over it.
    indexes.forEach((n) =>
      later(HOLD + (reduceMotion() ? 0 : n * WIPE + 40), () => {
        const place = places[last - n];
        place.set({ ...place(), shown: false });
      }),
    );
  };

  const show = (value: string) => {
    places.forEach((place, i) => {
      const { digit, shown, wrong } = place();
      if (i < value.length) {
        if (!shown || wrong || digit !== value[i]) place.set({ digit: value[i], shown: true, wrong: false });
      } else if (shown) place.set({ digit, shown: false, wrong: false });
    });
  };

  let before: CodeState | undefined;
  effect(() => {
    const { state, value } = props;
    const ready = width() > 0;
    untracked(() => {
      if (!ready) return;
      const first = before === undefined;
      const entered = state !== before;
      before = state;
      if (entered) {
        stopTimers();
        refused.set(false);
        if (state === "right") return void open();
        if (cover() === "open") close();
        if (state === "wrong") return refuse();
        if (state === "checking") {
          show(value);
          moveLens(last);
          if (!reduceMotion()) void look();
          return;
        }
      }
      // A wrong code is taken away by its own timers.
      if (state === "wrong" || state === "right") return;
      show(value);
      const place = Math.min(value.length, last);
      if (first) lens.set(place * step());
      else moveLens(place);
    });
  });

  const right = () => props.state === "right";
  const inset = STRIP.inset;
  const coverShape = () =>
    cover() === "open"
      ? `inset(0px 0px 0px 0px round ${STRIP.radius}px)`
      : `inset(${inset}px ${Math.max(width() - step() - from(), 0) + inset}px ${inset}px ${from() + inset}px round ${STRIP.radius - inset}px)`;
  const coverMoves = () => (cover() === "open" ? 260 : cover() === "closing" ? 180 : 0);

  return (
    <View
      onLayout={(e) => width.set(e.bounds.size.width)}
      style={{
        height: STRIP.height,
        borderRadius: STRIP.radius,
        backgroundColor: refused() ? "#f8dfda" : TRACK,
        outlineWidth: 2,
        outlineOffset: 2,
        outlineStyle: "solid",
        outlineColor: focused() && !right() ? "#2b6cb0" : "transparent",
        translate: [shake, 0],
        ...change("backgroundColor", 140),
      }}
    >
      <View accessibilityElementsHidden style={{ position: "absolute", left: 0, top: 0, right: 0, bottom: 0, pointerEvents: "none" }}>
        <Each of={indexes.slice(1)}>
          {(i: () => number) => (
            <View
              style={{
                position: "absolute",
                left: i() * step() - 0.5,
                top: 26,
                width: 1,
                height: STRIP.height - 52,
                backgroundColor: "#b4bec7",
              }}
            />
          )}
        </Each>
        <View
          style={{
            position: "absolute",
            left: STRIP.inset,
            top: STRIP.inset,
            width: Math.max(step() - 2 * STRIP.inset, 0),
            height: STRIP.height - 2 * STRIP.inset,
            borderRadius: STRIP.radius - STRIP.inset,
            backgroundColor: "#ffffff",
            boxShadow: "0 0 0 0.5px rgba(22,34,46,0.10), 0 1px 3px rgba(22,34,46,0.14)",
            translate: [lens, 0],
            opacity: props.disabled ? 0 : 1,
            ...change("opacity", 140),
          }}
        />
        <Each of={indexes}>
          {(i: () => number) => {
            const place = places[i()];
            return (
              <Text
                style={{
                  position: "absolute",
                  left: i() * step(),
                  top: (STRIP.height - 44) / 2,
                  width: step(),
                  textAlign: "center",
                  fontSize: 34,
                  lineHeight: 44,
                  fontWeight: "600",
                  fontVariant: ["tabular-nums"],
                  color: place().wrong ? RED : INK,
                  opacity: place().shown ? 1 : 0,
                  scale: place().shown ? 1 : 0.94,
                  ...change("opacity, transform, color", place().shown ? 90 : 110),
                }}
              >
                {place().digit}
              </Text>
            );
          }}
        </Each>
        <View
          style={{
            position: "absolute",
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
            flexDirection: "row",
            alignItems: "center",
            justifyContent: "center",
            backgroundColor: GREEN,
            clipPath: coverShape(),
            opacity: cover() === "away" ? 0 : 1,
            // Closed, it stays where it is and lets the lens through.
            ...(cover() === "away" ? change("opacity", 120) : change("clip-path", coverMoves())),
          }}
        >
          <View
            style={{
              flexDirection: "row",
              alignItems: "center",
              gap: 9,
              opacity: cover() === "open" ? 1 : 0,
              ...change("opacity", cover() === "open" ? 140 : 60, cover() === "open" ? 110 : 0),
            }}
          >
            <Image src={CHECK} style={{ pointerEvents: "none", width: 22, height: 22, tintColor: "#ffffff" }} />
            <Text style={{ fontSize: 18, lineHeight: 26, fontWeight: "600", color: "#ffffff" }}>{props.done}</Text>
          </View>
        </View>
      </View>

      {/* A plain field, not an OtpInput: that one asks the system for the codes of
          this device's own messages, and this code is on someone else's phone. */}
      <Input
        ref={(field) => props.ref?.(field)}
        value={props.value}
        disabled={props.disabled || right()}
        autoComplete="off"
        keyboardType="number-pad"
        accessibilityLabel={props.label}
        onChange={({ value }) => {
          const digits = value.replace(/\D/g, "").slice(0, props.length);
          const grown = digits.length > props.value.length;
          props.onChange(digits);
          if (grown && digits.length === props.length) props.onComplete(digits);
        }}
        onFocus={() => {
          focused.set(true);
          props.onFocusChange?.(true);
        }}
        onBlur={() => {
          focused.set(false);
          props.onFocusChange?.(false);
        }}
        style={{
          position: "absolute",
          left: 0,
          top: 0,
          right: 0,
          bottom: 0,
          borderRadius: STRIP.radius,
          color: "transparent",
          caretColor: "transparent",
          selectionColor: "transparent",
        }}
      />
    </View>
  );
}

const KEYS = ["1", "2", "3", "4", "5", "6", "7", "8", "9", "", "0", "back"];
const FOCUS = "focus-visible:outline-2 focus-visible:outline-blue-700";

/** Digits large enough for a thumb, and for gloves. */
export function Keypad(props: { height: number; disabled?: boolean; onDigit: (digit: string) => void; onBack: () => void }) {
  return (
    <View
      role="group"
      accessibilityLabel="Digits"
      style={{ flexDirection: "row", flexWrap: "wrap", opacity: props.disabled ? 0.35 : 1, ...change("opacity", 140) }}
    >
      <Each of={KEYS}>
        {(key: () => string) => (
          <View style={{ width: "33.333%", height: props.height, padding: 3 }}>
            <If when={key() !== ""}>
              <Button
                disabled={props.disabled}
                accessibilityLabel={key() === "back" ? "Delete the last digit" : key()}
                onPress={() => (key() === "back" ? props.onBack() : props.onDigit(key()))}
                class={`flex-1 items-center justify-center rounded-xl hover:bg-[#eef2f5] active:bg-[#dbe3e9] ${FOCUS}`}
                style={{ cursor: "pointer" }}
              >
                <Text style={{ fontSize: key() === "back" ? 16 : 27, lineHeight: 34, fontWeight: "500", color: INK }}>
                  {key() === "back" ? "Delete" : key()}
                </Text>
              </Button>
            </If>
          </View>
        )}
      </Each>
    </View>
  );
}

/** One of several things in the same place; the others are out of reach. */
function Phase(props: { active: boolean; children: JSX.Element }) {
  return (
    <View
      accessibilityElementsHidden={!props.active}
      style={{
        position: "absolute",
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
        pointerEvents: props.active ? "auto" : "none",
        opacity: props.active ? 1 : 0,
        ...change("opacity", props.active ? 160 : 80, props.active ? 60 : 0),
      }}
    >
      {props.children}
    </View>
  );
}

// The page around it: a courier hands parcels over, each against the code its
// recipient was sent.

interface Stop {
  name: string;
  address: string;
  parcels: string;
  distance: string;
  codes: string[];
}

const STOPS: Stop[] = [
  { name: "Ines Adler", address: "14 Wickerby Lane, 2nd floor", parcels: "2 parcels", distance: "350 m", codes: ["4827", "9016"] },
  {
    name: "Tomas Kestrel-Whitcombe",
    address: "3 Old Quernstone Road, Unit 12, side door",
    parcels: "1 parcel",
    distance: "1.2 km",
    codes: ["3358", "7241"],
  },
  { name: "Noor Haddad", address: "88 Pippinthorn Hill", parcels: "3 parcels", distance: "600 m", codes: ["6190", "2574"] },
];
const FIRST = 7;
const ROUND = 24;
const TRIES = 3;

/** Stands for the server: it takes a moment to answer. */
const ask = (code: string, right: string) => new Promise<boolean>((answer) => setTimeout(() => answer(code === right), 700));

type Note = "ask" | "checking" | "wrong" | "locked" | "sent";

function Handover() {
  const at = signal(0);
  const code = signal("");
  const state = signal<CodeState>("editing");
  const tries = signal(TRIES);
  const sends = signal(0);
  const refused = signal("");
  const time = signal("");
  const note = signal<Note>("ask");

  const stop = () => STOPS[at() % STOPS.length];
  const next = () => STOPS[(at() + 1) % STOPS.length];
  const number = () => ((FIRST - 1 + at()) % ROUND) + 1;
  const right = () => stop().codes[sends() % stop().codes.length];
  const first = () => stop().name.split(" ")[0];
  const done = () => state() === "right";
  const locked = () => tries() === 0;

  const say = (): string =>
    ({
      ask: `Ask ${first()} for the 4-digit code`,
      checking: "Checking the code",
      wrong: `${refused()} is not the code. ${tries() === 1 ? "1 try left" : `${tries()} tries left`}`,
      locked: `${refused()} is not the code. Send a new one`,
      sent: `New code sent to ${first()}`,
    })[note()];

  /** The field takes its own keys; anywhere else in the card they come here. */
  let inField = false;
  /** Who uses a keyboard is led on to what comes next; on a touch screen that would only call up the system's keys. */
  let byKeyboard = false;
  let field: Focusable | undefined;
  let goButton: ViewRef | undefined;
  let sendButton: ViewRef | undefined;
  const lead = (to: () => Focusable | undefined) => byKeyboard && setTimeout(() => to()?.focus(), 0);

  /** Which answer is waited for: changing the code drops the last. */
  let asked = 0;
  cleanup(() => ++asked);
  const verify = async (value: string) => {
    const mine = ++asked;
    state.set("checking");
    note.set("checking");
    const ok = await ask(value, right());
    if (mine !== asked) return;
    if (ok) {
      time.set(new Date().toLocaleTimeString([], { hour: "numeric", minute: "2-digit" }));
      state.set("right");
      lead(() => goButton);
      announce(`Handed over to ${stop().name}`);
      return;
    }
    refused.set(value);
    tries.set(tries() - 1);
    state.set("wrong");
    code.set("");
    note.set(locked() ? "locked" : "wrong");
    if (locked()) lead(() => sendButton);
    announce(say());
  };
  const edit = (value: string) => {
    asked++;
    state.set("editing");
    code.set(value);
    if (note() === "checking" || (note() !== "ask" && value !== "")) note.set("ask");
  };
  const press = (digit: string) => {
    if (locked() || done() || code().length === 4) return;
    const value = code() + digit;
    edit(value);
    if (value.length === 4) void verify(value);
  };
  const back = () => code() !== "" && !done() && edit(code().slice(0, -1));
  const send = () => {
    edit("");
    sends.set(sends() + 1);
    tries.set(TRIES);
    note.set("sent");
    lead(() => field);
    announce(say());
  };
  const goOn = () => {
    edit("");
    at.set(at() + 1);
    sends.set(0);
    tries.set(TRIES);
    note.set("ask");
    lead(() => field);
    announce(`Stop ${number()}, ${stop().name}`);
  };

  const narrow = () => windowSize().width < 480;
  /** On a phone the keys take what height there is. */
  const key = () => (narrow() ? Math.max(50, Math.min(84, (windowSize().height - 390) / 4)) : windowSize().height < 700 ? 50 : 60);

  return (
    <View style={{ width: Math.min(windowSize().width, 392), gap: 14 }}>
      <View
        onKeyDown={(e) => {
          if (inField) return;
          byKeyboard = true;
          if (/^[0-9]$/.test(e.key)) press(e.key);
          else if (e.key === "Backspace") back();
        }}
        style={{
          padding: 20,
          backgroundColor: "#ffffff",
          borderRadius: narrow() ? 0 : 26,
          boxShadow: narrow() ? undefined : "0 0 0 0.5px rgba(22,34,46,0.10), 0 10px 30px rgba(22,34,46,0.08)",
        }}
      >
        <View style={{ flexDirection: "row", justifyContent: "space-between" }}>
          <Text style={{ fontSize: 14, lineHeight: 20, color: MUTED }}>{`Stop ${number()} of ${ROUND}`}</Text>
          <Text style={{ fontSize: 14, lineHeight: 20, fontWeight: "600", color: INK }}>{stop().parcels}</Text>
        </View>
        <Text
          role="header"
          style={{ numberOfLines: 1, marginTop: 8, fontSize: 25, lineHeight: 32, fontWeight: "700", letterSpacing: -0.4, color: INK }}
        >
          {stop().name}
        </Text>
        <Text style={{ numberOfLines: 1, fontSize: 16, lineHeight: 24, color: MUTED }}>{stop().address}</Text>

        <View style={{ marginTop: 20 }}>
          <CodeStrip
            length={4}
            value={code()}
            state={state()}
            disabled={locked()}
            label={`Code from ${stop().name}, 4 digits`}
            done={`Handed over at ${time()}`}
            ref={(it) => (field = it)}
            onChange={(value) => {
              byKeyboard = true;
              edit(value);
            }}
            onComplete={(value) => void verify(value)}
            onFocusChange={(on) => (inField = on)}
          />
        </View>

        <View style={{ height: 44 + 4 * key() + 50 }}>
          <Phase active={!done()}>
            <View style={{ height: 44, justifyContent: "center" }}>
              <Text
                style={{
                  fontSize: 15,
                  lineHeight: 22,
                  textAlign: "center",
                  fontWeight: note() === "wrong" || note() === "locked" ? "600" : "400",
                  color: note() === "wrong" || note() === "locked" ? RED : MUTED,
                }}
              >
                {say()}
              </Text>
            </View>
            <Keypad height={key()} disabled={locked() || done()} onDigit={(digit) => {
                byKeyboard = false;
                press(digit);
              }}
              onBack={back} />
            <Button
              ref={(it) => (sendButton = it)}
              disabled={done()}
              onPress={send}
              class={`mt-1.5 h-11 items-center justify-center rounded-xl transition-colors duration-100 ${FOCUS} ${locked() ? "bg-[#16222e] hover:bg-[#27384a] active:bg-[#0c141c]" : "hover:bg-[#eef2f5] active:bg-[#dbe3e9]"}`}
              style={{ cursor: "pointer" }}
            >
              <Text
                style={{ fontSize: 15, lineHeight: 22, fontWeight: "600", color: locked() ? "#ffffff" : INK }}
              >{`Send ${first()} a new code`}</Text>
            </Button>
          </Phase>
          <Phase active={done()}>
            <View style={{ flex: 1, justifyContent: "space-between", paddingTop: 26 }}>
              <View style={{ gap: 2 }}>
                <Text style={{ fontSize: 14, lineHeight: 20, color: MUTED }}>Next stop</Text>
                <Text style={{ numberOfLines: 1, fontSize: 22, lineHeight: 30, fontWeight: "600", letterSpacing: -0.3, color: INK }}>
                  {next().name}
                </Text>
                <Text style={{ numberOfLines: 1, fontSize: 16, lineHeight: 24, color: MUTED }}>{next().address}</Text>
                <Text
                  style={{ marginTop: 10, fontSize: 15, lineHeight: 22, color: INK }}
                >{`${next().parcels} · ${next().distance} away`}</Text>
              </View>
              <Button
                ref={(it) => (goButton = it)}
                disabled={!done()}
                onPress={goOn}
                class={`mt-5 h-13 items-center justify-center rounded-2xl bg-[#16222e] hover:bg-[#27384a] active:bg-[#0c141c] active:scale-98 focus-visible:outline-offset-2 ${FOCUS}`}
                style={{ cursor: "pointer" }}
              >
                <Text
                  style={{ fontSize: 17, lineHeight: 24, fontWeight: "600", color: "#ffffff" }}
                >{`Go to stop ${(number() % ROUND) + 1}`}</Text>
              </Button>
            </View>
          </Phase>
        </View>
      </View>
      <Text style={{ fontSize: 14, lineHeight: 20, textAlign: "center", color: MUTED }}>
        {done() ? " " : `On ${first()}'s phone: ${right()}`}
      </Text>
    </View>
  );
}

function App() {
  setColorScheme("light");
  return (
    <View style={{ flex: 1, backgroundColor: windowSize().width < 480 ? "#ffffff" : "#edf1f4" }}>
      <Scroll
        style={{ flex: 1 }}
        contentStyle={{ minHeight: windowSize().height, alignItems: "center", justifyContent: "center", paddingVertical: 16 }}
      >
        <Handover />
      </Scroll>
    </View>
  );
}

mount(App);
