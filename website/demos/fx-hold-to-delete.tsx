// Deleting without a dialog. While the button is held it fills, and on the project itself each thing that goes is
// struck out in its turn, with what that means beside it; the one that stays says so. Everything is one native value,
// so letting go plays it back from wherever it is. Only letting go of a full button deletes, and Undo takes its place.
//
// What to take: `HoldToDelete` is the button with its undo. `Plan` and `Row` show what goes while it fills, from the
// same animated value.
import {
  announce,
  cleanup,
  createAnimatedValue,
  Easing,
  type KeyEvent,
  LayoutAnimation,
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
import { Button } from "nsh/base";

const HOLD = 1100;
/** Undo waits this long, and longer while it is pointed at. */
const UNDO = 10000;

interface Part {
  name: string;
  /** What deleting does to it. */
  then: string;
  stays?: boolean;
}
interface Project {
  name: string;
  about: string;
  color: string;
  plans: number;
  parts: Part[];
}
const PROJECTS: Project[] = [
  {
    name: "Harbour house",
    about: "Edited yesterday",
    color: "#dfe8ea",
    plans: 24,
    parts: [
      { name: "24 drawings", then: "Deleted" },
      { name: "8 site photos", then: "Deleted" },
      { name: "Link shared with 3 people", then: "Stops working" },
      { name: "2 invoices", then: "Stay in Billing", stays: true },
    ],
  },
  {
    name: "Mill Street studio",
    about: "Edited last week",
    color: "#ece4d6",
    plans: 11,
    parts: [
      { name: "11 drawings", then: "Deleted" },
      { name: "Comments from 2 people", then: "Deleted" },
      { name: "5 invoices", then: "Stay in Billing", stays: true },
    ],
  },
  {
    name: "Garden pavilion",
    about: "Edited in October",
    color: "#e2e8da",
    plans: 6,
    parts: [
      { name: "6 drawings", then: "Deleted" },
      { name: "Materials list", then: "Deleted" },
    ],
  },
];

const PADDING = 18;
const column = () => Math.min(windowSize().width - 32, 440);

const INK = "#24211e";
const QUIET = "#69635c";
const RED = "#b3301f";
const move = () => {
  if (reduceMotion()) return;
  LayoutAnimation.configureNext({
    duration: 260,
    create: { type: "easeOut", property: "opacity" },
    update: { type: "bezier", bezier: [0.22, 1, 0.36, 1] },
    delete: { type: "easeOut", property: "opacity", duration: 120 },
  });
};

type Value = ReturnType<typeof createAnimatedValue>;

/** A drawing in small: walls on tinted paper. */
function Plan(props: { color: string; kind: number }) {
  const walls = [
    [[8, 9, 36, 1.5], [8, 9, 1.5, 26], [8, 34, 22, 1.5], [42.5, 9, 1.5, 17], [26, 9, 1.5, 12], [26, 25, 18, 1.5]],
    [[7, 14, 38, 1.5], [7, 14, 1.5, 18], [7, 31, 38, 1.5], [43.5, 14, 1.5, 18], [20, 14, 1.5, 10], [32, 22, 1.5, 10]],
    [[12, 7, 28, 1.5], [12, 7, 1.5, 30], [12, 36, 12, 1.5], [38.5, 7, 1.5, 30], [30, 36, 10, 1.5], [12, 20, 16, 1.5]],
    [[8, 10, 20, 1.5], [8, 10, 1.5, 24], [8, 33, 36, 1.5], [42.5, 20, 1.5, 14], [27, 10, 1.5, 11], [27, 20, 17, 1.5]],
  ][props.kind % 4];
  return (
    <View style={{ width: 52, height: 44, borderRadius: 7, backgroundColor: props.color }}>
      {walls.map(([left, top, width, height]) => (
        <View style={{ position: "absolute", left, top, width, height, backgroundColor: "#4d5a60" }} />
      ))}
    </View>
  );
}

/** One thing in the project, and its turn while the button fills. */
function Row(props: { part: Part; from: number; to: number; held: Value; told: Value }) {
  const turn = props.held.interpolate({ inputRange: [props.from, props.to], outputRange: [0, 1], extrapolate: "clamp" });
  const word = turn.add(props.told).interpolate({ inputRange: [0, 1], outputRange: [0, 1], extrapolate: "clamp" });
  return (
    <View style={{ height: 34, flexDirection: "row", alignItems: "center", justifyContent: "space-between" }}>
      <View>
        <Text
          style={{
            fontSize: 15,
            lineHeight: 20,
            color: INK,
            opacity: props.part.stays ? 1 : turn.interpolate({ inputRange: [0, 1], outputRange: [1, 0.68] }),
          }}
        >
          {props.part.name}
        </Text>
        <If when={!props.part.stays}>
          <View
            style={{
              position: "absolute",
              left: -2,
              right: -2,
              top: 10,
              height: 1.5,
              borderRadius: 1,
              backgroundColor: RED,
              transformOrigin: "left",
              scale: [turn, 1],
            }}
          />
        </If>
      </View>
      <Text style={{ fontSize: 14, fontWeight: "500", color: props.part.stays ? "#23684a" : RED, opacity: word }}>{props.part.then}</Text>
    </View>
  );
}

function HoldToDelete(props: { name: string; held: Value; told: Value; onDelete: (byKey: boolean) => void }) {
  type State = "rest" | "held" | "full" | "off" | "armed";
  const state = signal<State>("rest");
  const hint = signal(false);
  const label = () =>
    ({ rest: "Hold to delete", held: "Keep holding", full: "Let go to delete", off: "Let go to keep it", armed: "Press again to delete" })[
      state()
    ];

  let button: ViewRef | undefined;
  let box = { left: 0, top: 0, right: 0, bottom: 0 };
  let since = 0;
  let byKey = false;
  let timer: ReturnType<typeof setTimeout> | undefined;
  cleanup(() => clearTimeout(timer));

  const fill = async () => {
    state.set("held");
    // Taken up again on its way back, it goes on from there.
    const { value } = await props.held.stop();
    if (state() !== "held") return;
    const { finished } = await props.held.timing(1, { duration: HOLD * (1 - value), easing: Easing.linear });
    if (finished && state() === "held") {
      state.set("full");
      announce("Let go to delete");
    }
  };
  const back = async (to: State) => {
    state.set(to);
    const { value } = await props.held.stop();
    if (state() !== to) return;
    props.held.timing(0, { duration: 120 + 200 * value, easing: Easing.out(Easing.cubic) });
  };
  const tell = (long = 4200) => {
    clearTimeout(timer);
    hint.set(true);
    props.told.timing(1, { duration: 180 });
    timer = setTimeout(quiet, long);
  };
  const quiet = () => {
    clearTimeout(timer);
    hint.set(false);
    props.told.timing(0, { duration: 200 });
    if (state() === "armed") state.set("rest");
  };

  const down = async () => {
    since = Date.now();
    clearTimeout(timer);
    hint.set(false);
    props.told.timing(0, { duration: 200 });
    fill();
    const at = await button?.measure();
    if (!at) return;
    const { x, y } = at.pagePosition;
    box = { left: x - 24, top: y - 24, right: x + at.bounds.size.width + 24, bottom: y + at.bounds.size.height + 24 };
  };
  const over = (x: number, y: number) => {
    if (box.right === 0) return;
    const on = x >= box.left && x <= box.right && y >= box.top && y <= box.bottom;
    if (!on && (state() === "held" || state() === "full")) back("off");
    else if (on && state() === "off") fill();
  };
  const up = () => {
    const was = state();
    if (was === "full") {
      state.set("rest");
      props.onDelete(byKey);
      return;
    }
    back("rest");
    if (was === "held" && Date.now() - since < 300) {
      tell();
      announce("Hold the button until it is full. Undo comes after it.");
    }
  };
  // A key holds as a finger does. A screen reader cannot hold: it presses twice.
  let keyAt = 0;
  const isKey = (e: KeyEvent) => e.key === "Enter" || e.key === " ";
  const press = () => {
    const now = Date.now();
    if (now - keyAt < 100) return;
    const gap = now - since;
    since = now;
    if (state() !== "armed") {
      state.set("armed");
      tell(8000);
      announce(`Press again to delete ${props.name}`);
    } else if (gap > 700) {
      quiet();
      props.onDelete(true);
    }
  };

  const face = (color: string) => (
    <Text style={{ fontSize: 16, lineHeight: 22, fontWeight: "600", color }}>{label()}</Text>
  );
  const width = () => column() - 2 * PADDING;
  const slide = () => props.held.interpolate({ inputRange: [0, 1], outputRange: [-width(), 0] });
  const against = () => props.held.interpolate({ inputRange: [0, 1], outputRange: [width(), 0] });
  return (
    <View style={{ marginTop: 14 }}>
      <View
        ref={(ref) => (button = ref)}
        testID="hold"
        role="button"
        focusable
        accessibilityLabel={state() === "armed" ? `Press again to delete ${props.name}` : `Delete ${props.name}`}
        onTouchStart={() => {
          byKey = false;
          down();
        }}
        onTouchMove={(e) => over(e.nativeEvent.pageX, e.nativeEvent.pageY)}
        onTouchEnd={up}
        onTouchCancel={() => back("rest")}
        onKeyDown={(e) => {
          if (e.key === "Escape" && state() !== "rest") back("off");
          if (!isKey(e)) return;
          keyAt = Date.now();
          byKey = true;
          if (!e.repeat) down();
        }}
        onKeyUp={(e) => {
          if (!isKey(e)) return;
          keyAt = Date.now();
          up();
        }}
        onPress={(e) => {
          if (e.clickCount === 0) setTimeout(press, 0);
        }}
        onBlur={() => {
          if (state() === "armed") quiet();
          else if (state() !== "rest") back("rest");
        }}
        class="active:scale-98 focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-blue-600"
        style={{
          height: 50,
          borderRadius: 13,
          overflow: "hidden",
          alignItems: "center",
          justifyContent: "center",
          backgroundColor: "#f8e6e2",
          cursor: "pointer",
          userSelect: "none",
        }}
      >
        {face("#a02818")}
        <View
          style={{
            position: "absolute",
            left: 0,
            right: 0,
            top: 0,
            bottom: 0,
            overflow: "hidden",
            backgroundColor: RED,
            translate: [slide(), 0],
          }}
        >
          <View accessibilityElementsHidden style={{ flex: 1, alignItems: "center", justifyContent: "center", translate: [against(), 0] }}>
            {face("#ffffff")}
          </View>
        </View>
      </View>
      <View style={{ height: 32, justifyContent: "flex-end", alignItems: "center" }}>
        <Text style={{ fontSize: 14, lineHeight: 20, color: hint() ? INK : QUIET }}>
          {hint() && state() !== "armed" ? "Keep it pressed until it is full" : "You can undo it afterwards"}
        </Text>
      </View>
    </View>
  );
}

function Card(props: { project: Project; open: boolean; focus: boolean; onOpen: () => void; onDelete: (byKey: boolean) => void }) {
  const held = createAnimatedValue(0);
  const told = createAnimatedValue(0);
  const { parts, color, plans } = props.project;
  const going = parts.filter((part) => !part.stays).length;
  // The turns end a little before the button is full: what it does has been seen by then.
  const turn = (i: number) => {
    const each = 0.86 / going;
    return i < going ? { from: 0.06 + i * each, to: 0.06 + (i + 0.8) * each } : { from: 0.1, to: 0.3 };
  };
  const first = turn(0);
  return (
    <View
      style={{ borderRadius: 18, backgroundColor: "#ffffff", boxShadow: "0 1px 2px rgba(50,40,30,0.08), 0 4px 14px rgba(50,40,30,0.05)" }}
    >
      <Button
        ref={(ref) => {
          if (props.focus) setTimeout(() => ref?.focus(), 0);
        }}
        onPress={props.onOpen}
        accessibilityState={{ expanded: props.open }}
        class="focus-visible:outline-2 focus-visible:outline-blue-600"
        style={{ height: 72, paddingHorizontal: 18, borderRadius: 18, flexDirection: "row", alignItems: "center", gap: 14 }}
      >
        <View style={{ flex: 1, gap: 2 }}>
          <Text style={{ fontSize: 17, lineHeight: 23, fontWeight: "600", color: INK }}>{props.project.name}</Text>
          <Text style={{ fontSize: 14, lineHeight: 19, color: QUIET }}>{props.project.about}</Text>
        </View>
        <View
          style={{
            width: 20,
            height: 20,
            alignItems: "center",
            justifyContent: "center",
            rotate: props.open ? "180deg" : "0deg",
            transitionProperty: "rotate",
            transitionDuration: reduceMotion() ? 0 : 200,
          }}
        >
          <View
            style={{
              width: 9,
              height: 9,
              marginTop: -5,
              borderRightWidth: 1.75,
              borderBottomWidth: 1.75,
              borderColor: QUIET,
              rotate: "45deg",
            }}
          />
        </View>
      </Button>
      <If when={props.open}>
        <View style={{ paddingHorizontal: PADDING, paddingBottom: 8 }}>
          <View accessibilityElementsHidden style={{ flexDirection: "row", alignItems: "center", gap: 8, marginBottom: 12 }}>
            {[0, 1, 2, 3].map((i) => (
              <View
                style={{
                  opacity: held.interpolate({
                    inputRange: [first.from + i * 0.03, first.to + i * 0.03],
                    outputRange: [1, 0.28],
                    extrapolate: "clamp",
                  }),
                  scale: held.interpolate({
                    inputRange: [first.from + i * 0.03, first.to + i * 0.03],
                    outputRange: [1, reduceMotion() ? 1 : 0.94],
                    extrapolate: "clamp",
                  }),
                }}
              >
                <Plan color={color} kind={i} />
              </View>
            ))}
            <Text style={{ fontSize: 14, color: QUIET, marginLeft: 2 }}>{`+${plans - 4}`}</Text>
          </View>
          {parts.map((part, i) => (
            <Row part={part} {...turn(i)} held={held} told={told} />
          ))}
          <HoldToDelete name={props.project.name} held={held} told={told} onDelete={props.onDelete} />
        </View>
      </If>
    </View>
  );
}

/** What is left of a deleted project: one line in its place. */
function Gone(props: { name: string; focus: boolean; onUndo: (byKey: boolean) => void; onOver: () => void }) {
  let timer: ReturnType<typeof setTimeout> | undefined;
  const wait = () => {
    clearTimeout(timer);
    timer = setTimeout(props.onOver, UNDO);
  };
  const stay = () => clearTimeout(timer);
  if (!props.focus) wait();
  cleanup(stay);
  return (
    <View
      onMouseEnter={stay}
      onMouseLeave={wait}
      style={{ height: 52, paddingLeft: 18, flexDirection: "row", alignItems: "center", justifyContent: "space-between" }}
    >
      <Text style={{ fontSize: 15, color: QUIET }}>{`${props.name} deleted`}</Text>
      <Button
        testID="undo"
        ref={(ref) => {
          if (props.focus) setTimeout(() => ref?.focus(), 0);
        }}
        onPress={() => props.onUndo(props.focus)}
        onFocusIn={stay}
        onFocusOut={wait}
        accessibilityLabel={`Undo: bring back ${props.name}`}
        class="focus-visible:outline-2 focus-visible:outline-blue-600 hover:bg-black/5 active:scale-97"
        style={{ height: 44, paddingHorizontal: 18, borderRadius: 12, alignItems: "center", justifyContent: "center" }}
      >
        <Text style={{ fontSize: 15, fontWeight: "600", color: INK }}>Undo</Text>
      </Button>
    </View>
  );
}

function App() {
  setColorScheme("light");
  const open = signal<string | null>(PROJECTS[0].name);
  const gone = signal<Record<string, "undo" | "undo-focus" | "over" | undefined>>({});
  /** The project that a key brought back: the focus goes there. */
  const back = signal("");
  const mark = (name: string, to: "undo" | "undo-focus" | "over" | undefined) => {
    move();
    gone.set({ ...gone(), [name]: to });
  };
  return (
    <Scroll style={{ flex: 1, backgroundColor: "#f3f1ed" }}>
      <View style={{ alignItems: "center", paddingVertical: Math.max(24, windowSize().height * 0.09) }}>
        <View style={{ width: column(), gap: 12 }}>
          <Text style={{ fontSize: 26, lineHeight: 34, fontWeight: "700", color: INK, marginLeft: 2, marginBottom: 6 }}>Projects</Text>
          {PROJECTS.map((project) => (
            <>
              <If when={!gone()[project.name]}>
                <Card
                  project={project}
                  open={open() === project.name}
                  focus={untracked(back) === project.name}
                  onOpen={() => {
                    move();
                    open.set(open() === project.name ? null : project.name);
                  }}
                  onDelete={(byKey) => {
                    mark(project.name, byKey ? "undo-focus" : "undo");
                    announce(`${project.name} deleted`);
                  }}
                />
              </If>
              <If when={gone()[project.name] === "undo" || gone()[project.name] === "undo-focus"}>
                <Gone
                  name={project.name}
                  focus={gone()[project.name] === "undo-focus"}
                  onUndo={(byKey) => {
                    back.set(byKey ? project.name : "");
                    mark(project.name, undefined);
                    open.set(project.name);
                    announce(`${project.name} is back`);
                  }}
                  onOver={() => mark(project.name, "over")}
                />
              </If>
            </>
          ))}
          <If when={PROJECTS.every((project) => gone()[project.name] === "over")}>
            <View style={{ alignItems: "center", paddingTop: 60, gap: 8 }}>
              <Text style={{ fontSize: 15, color: QUIET }}>No projects left</Text>
              <Button
                onPress={() => {
                  move();
                  gone.set({});
                  open.set(PROJECTS[0].name);
                }}
                class="focus-visible:outline-2 focus-visible:outline-blue-600 hover:bg-black/5 active:scale-97"
                style={{ height: 44, paddingHorizontal: 18, borderRadius: 12, alignItems: "center", justifyContent: "center" }}
              >
                <Text style={{ fontSize: 15, fontWeight: "600", color: INK }}>Start over</Text>
              </Button>
            </View>
          </If>
        </View>
      </View>
    </Scroll>
  );
}

mount(App);
