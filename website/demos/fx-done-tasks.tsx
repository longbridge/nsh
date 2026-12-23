// Inspired by To-do list where done tasks sink to the bottom by Maksym Kunytsia: https://kitesmotion.com/a/to-do-list-where-done-tasks-sink-to-the-bottom-200184
//
// The list a café goes through before it opens. A ticked task sinks below the ones that are left, but not at once: the
// list holds still while somebody is still ticking, so the next task is where the finger expects it, and settles when
// the hand rests. Unticked, a task goes back to its own place.
//
// What to take: `createChecklist` holds the tasks and when to settle.
import {
  announce,
  cleanup,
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
  type ViewStyle,
} from "nsh";
import { Button, Checkbox } from "nsh/base";

// ---------------------------------------------------------------------------------
// Data

interface Task {
  id: string;
  name: string;
  note: string;
}
const TASKS: Task[] = [
  { id: "lights", name: "Lights and heating on", note: "Panel behind the bar" },
  { id: "machine", name: "Warm up the coffee machine", note: "Needs 25 minutes" },
  { id: "bread", name: "Take in the bread", note: "Side door, from 7:15" },
  { id: "till", name: "Count the till", note: "Start with 150 in change" },
  { id: "milk", name: "Fill the milk fridge", note: "Oat milk is in the cellar" },
  { id: "tables", name: "Set the tables outside", note: "Four tables, if it stays dry" },
  { id: "board", name: "Write the lunch board", note: "Soup: leek and potato" },
];

// ---------------------------------------------------------------------------------
// State

/** How long the list holds still after the last tick. */
const REST = 700;

function createChecklist(tasks: Task[]) {
  /** The done tasks and the time each was done, the latest first. */
  const done = signal<{ id: string; time: string }[]>([]);
  /** The done tasks that have already sunk, in the order they lie. */
  const sunk = signal<string[]>([]);
  let timer: ReturnType<typeof setTimeout> | undefined;
  cleanup(() => clearTimeout(timer));

  const settle = () => {
    const next = done().map((d) => d.id);
    if (next.join() === sunk().join()) return;
    if (!reduceMotion()) LayoutAnimation.configureNext(SINK);
    sunk.set(next);
  };
  const settleSoon = () => {
    clearTimeout(timer);
    timer = setTimeout(settle, REST);
  };
  const isDone = (id: string) => done().some((d) => d.id === id);
  return {
    tasks,
    isDone,
    left: () => tasks.length - done().length,
    timeOf: (id: string) => done().find((d) => d.id === id)?.time,
    /** What the list shows, from the top. */
    open: () => tasks.filter((t) => !sunk().includes(t.id)),
    sunk: () => sunk().map((id) => tasks.find((t) => t.id === id)!),
    toggle(id: string) {
      const now = new Date();
      done.set(
        isDone(id)
          ? done().filter((d) => d.id !== id)
          : [{ id, time: `${now.getHours()}:${String(now.getMinutes()).padStart(2, "0")}` }, ...done()],
      );
      if (done().length === tasks.length) announce("Everything is done");
      settleSoon();
    },
    reset() {
      clearTimeout(timer);
      done.set([]);
      settle();
    },
  };
}
type Checklist = ReturnType<typeof createChecklist>;

// ---------------------------------------------------------------------------------
// Look

const INK = "#1b2322";
const GRAY = "#5f6b69";
const PAGE = "#f2f5f4";
const LINE = "#e3e9e7";
const TEAL = "#0f6b63";
const COLUMN = 480;
const ROW = 66;

/** Settles in about 320 ms and never passes its place. */
const SINK: LayoutAnimationConfig = {
  duration: 320,
  create: { type: "easeOut", property: "opacity", duration: 200 },
  update: { type: "spring", stiffness: 330, damping: 36.5, mass: 1 },
  delete: { type: "easeOut", property: "opacity", duration: 120 },
};

const FOCUS: ViewStyle = { outlineWidth: 2, outlineColor: TEAL, outlineOffset: -3 };
const QUICK: ViewStyle = {
  transitionProperty: "colors, opacity, transform",
  transitionDuration: 160,
  transitionTimingFunction: "ease-out",
};
const TITLE: TextStyle = { fontSize: 16, lineHeight: 22, fontWeight: "500", letterSpacing: -0.1, color: INK, numberOfLines: 1 };
const NOTE: TextStyle = { fontSize: 13.5, lineHeight: 19, color: GRAY, numberOfLines: 1, fontVariant: ["tabular-nums"] };

const CHECK = `data:image/svg+xml,${encodeURIComponent('<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24"><path d="m6 12.5 4 4L18.5 8" fill="none" stroke="#fff" stroke-width="2.6" stroke-linecap="round" stroke-linejoin="round"/></svg>')}`;

// ---------------------------------------------------------------------------------
// The list

function TaskRow(props: { task: Task; list: Checklist; top: number; first: boolean; sunk: boolean }) {
  const { task, list } = props;
  const done = () => list.isDone(task.id);
  return (
    // A sinking row passes behind the ones that are left.
    <View
      style={{
        position: "absolute",
        left: 0,
        right: 0,
        top: props.top,
        height: ROW,
        zIndex: props.sunk ? 0 : 1,
        backgroundColor: "#ffffff",
      }}
    >
      <Checkbox
        checked={done()}
        onChange={() => list.toggle(task.id)}
        style={{ flex: 1, flexDirection: "row", alignItems: "center", paddingLeft: 16, paddingRight: 18, gap: 14, borderRadius: 14 }}
        activeStyle={{ backgroundColor: "#f3f7f6" }}
        focusVisibleStyle={FOCUS}
      >
        <View
          style={{
            width: 26,
            height: 26,
            borderRadius: 13,
            borderWidth: 1.5,
            alignItems: "center",
            justifyContent: "center",
            borderColor: done() ? TEAL : "#a5b1ae",
            backgroundColor: done() ? TEAL : "#ffffff",
            ...QUICK,
          }}
        >
          <Image
            src={CHECK}
            fadeDuration={0}
            style={{ width: 18, height: 18, opacity: done() ? 1 : 0, scale: done() ? 1 : 0.7, ...QUICK }}
          />
        </View>
        <View style={{ flex: 1 }}>
          <Text style={{ ...TITLE, color: done() ? GRAY : INK, textDecorationLine: done() ? "line-through" : "none", ...QUICK }}>
            {task.name}
          </Text>
          <Text style={NOTE}>{done() ? `Done at ${list.timeOf(task.id)}` : task.note}</Text>
        </View>
      </Checkbox>
      <View
        style={{
          position: "absolute",
          left: 56,
          right: 18,
          top: 0,
          height: 1,
          backgroundColor: LINE,
          opacity: props.first ? 0 : 1,
          pointerEvents: "none",
        }}
      />
    </View>
  );
}

function TaskList(props: { list: Checklist }) {
  const { list } = props;
  const HEAD = 44;
  const open = () => list.open().map((t) => t.id);
  const sunk = () => list.sunk().map((t) => t.id);
  const split = () => open().length * ROW;
  const topOf = (id: string) => (sunk().includes(id) ? split() + HEAD + sunk().indexOf(id) * ROW : open().indexOf(id) * ROW);
  return (
    <View
      role="list"
      accessibilityLabel="Tasks"
      style={{
        height: list.tasks.length * ROW + (sunk().length ? HEAD : 0),
        borderRadius: 22,
        overflow: "hidden",
        backgroundColor: "#ffffff",
      }}
    >
      <View
        style={{
          position: "absolute",
          left: 18,
          right: 18,
          top: split(),
          height: HEAD,
          justifyContent: "flex-end",
          paddingBottom: 6,
          zIndex: 0,
          opacity: sunk().length ? 1 : 0,
          ...QUICK,
        }}
      >
        <Text accessibilityElementsHidden={!sunk().length} style={{ ...NOTE, fontWeight: "500" }}>
          Done · {sunk().length}
        </Text>
      </View>
      {list.tasks.map((task) => (
        <TaskRow
          task={task}
          list={list}
          top={topOf(task.id)}
          first={open()[0] === task.id || sunk()[0] === task.id}
          sunk={sunk().includes(task.id)}
        />
      ))}
    </View>
  );
}

function Progress(props: { list: Checklist }) {
  const count = () => props.list.tasks.length - props.list.left();
  return (
    <View
      role="progressbar"
      accessible
      accessibilityLabel="Tasks done"
      accessibilityValue={{ min: 0, max: props.list.tasks.length, now: count() }}
      style={{ flexDirection: "row", gap: 4 }}
    >
      {props.list.tasks.map((_, i) => (
        <View
          style={{
            flex: 1,
            height: 6,
            borderRadius: 3,
            backgroundColor: i < count() ? TEAL : "#d5dedb",
            ...QUICK,
            transitionDuration: 240,
          }}
        />
      ))}
    </View>
  );
}

function Opening(props: { tasks: Task[] }) {
  const list = createChecklist(props.tasks);
  const ready = () => list.left() === 0;
  return (
    <View style={{ flex: 1, backgroundColor: PAGE }}>
      <Scroll
        style={{ flex: 1 }}
        scrollbar={false}
        contentStyle={{
          alignItems: "center",
          paddingHorizontal: 16,
          paddingTop: safeArea().top + 28,
          paddingBottom: safeArea().bottom + 28,
        }}
      >
        <View style={{ width: "100%", maxWidth: COLUMN }}>
          <View style={{ paddingHorizontal: 6 }}>
            <Text style={{ ...NOTE, fontSize: 14 }}>Tuesday · Doors open at 8:00</Text>
            <View style={{ flexDirection: "row", alignItems: "center", marginTop: 2 }}>
              <Text role="header" style={{ flex: 1, fontSize: 30, lineHeight: 38, fontWeight: "600", letterSpacing: -0.9, color: INK }}>
                {ready() ? "Ready to open" : "Before we open"}
              </Text>
              <Button
                accessibilityElementsHidden={!ready()}
                disabled={!ready()}
                onPress={list.reset}
                hitSlop={6}
                style={{
                  height: 34,
                  paddingHorizontal: 14,
                  borderRadius: 17,
                  justifyContent: "center",
                  backgroundColor: "#dfeae7",
                  ...QUICK,
                }}
                activeStyle={{ scale: 0.96 }}
                disabledStyle={{ opacity: 0 }}
                focusVisibleStyle={{ ...FOCUS, outlineOffset: 2 }}
              >
                <Text style={{ fontSize: 14, fontWeight: "500", color: TEAL }}>Start over</Text>
              </Button>
            </View>
            <View style={{ marginTop: 14, marginBottom: 18, gap: 8 }}>
              <Progress list={list} />
              <Text style={NOTE}>{ready() ? "Everything is done" : `${list.left()} of ${list.tasks.length} left`}</Text>
            </View>
          </View>
          <TaskList list={list} />
        </View>
      </Scroll>
    </View>
  );
}

setColorScheme("light");
mount(() => <Opening tasks={TASKS} />);
