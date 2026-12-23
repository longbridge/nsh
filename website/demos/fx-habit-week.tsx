// Hold a day and it fills like ink rising in a glass; let go early and the ink sinks back. Seven filled days run
// together into one band. An empty day stays what it is, a day that can still be filled: nothing is counted as broken.
//
// What to take: `createWeek` holds the days and the last change, `Day` turns a hold into ink, `Band` joins a whole
// week.
import {
  type AnimatedValue,
  announce,
  createAnimatedValue,
  effect,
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

/** Springs there, or is there at once for people who ask for less motion. */
function springTo(value: AnimatedValue, to: number, config: Parameters<AnimatedValue["spring"]>[1]) {
  if (reduceMotion()) value.set(to);
  else value.spring(to, config);
}

// ---------------------------------------------------------------------------------
// Data

interface Habit {
  id: string;
  name: string;
  /** Dark enough for white letters. */
  ink: string;
  glass: string;
  /** Filled days of this week, Monday first. */
  days: string;
}
const HABITS: Habit[] = [
  { id: "walk", name: "Walk outside", ink: "#4a6b3e", glass: "#e6ece1", days: "xxxxxx." },
  { id: "read", name: "Read ten pages", ink: "#3a6489", glass: "#e1e9ef", days: "x.xx.x." },
  { id: "water", name: "Water before coffee", ink: "#9a4f2e", glass: "#f3e6de", days: "xxxxxxx" },
  { id: "stretch", name: "Stretch for five minutes", ink: "#75497a", glass: "#ece3ed", days: "..x..x." },
];
const DAYS = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"];

// ---------------------------------------------------------------------------------
// State

interface Change {
  habit: Habit;
  day: number;
  filled: boolean;
}

/** `today` counts from Monday; the days after it cannot be filled yet. */
function createWeek(habits: Habit[], today: number) {
  const filled = signal<Record<string, boolean[]>>(Object.fromEntries(habits.map((h) => [h.id, [...h.days].map((d) => d === "x")])));
  const last = signal<Change | undefined>(undefined);
  const set = (habit: Habit, day: number, to: boolean) =>
    filled.set({ ...filled(), [habit.id]: filled()[habit.id].map((f, i) => (i === day ? to : f)) });
  const count = (habit: Habit) => filled()[habit.id].filter(Boolean).length;
  return {
    habits,
    today,
    last,
    isFilled: (habit: Habit, day: number) => filled()[habit.id][day],
    count,
    whole: (habit: Habit) => count(habit) === DAYS.length,
    total: () => habits.reduce((n, h) => n + count(h), 0),
    turn(habit: Habit, day: number) {
      const to = !filled()[habit.id][day];
      set(habit, day, to);
      last.set({ habit, day, filled: to });
      announce(count(habit) === DAYS.length ? `${habit.name}, the whole week` : `${habit.name}, ${DAYS[day]} ${to ? "filled" : "empty"}`);
    },
    undo() {
      const change = last();
      if (!change) return;
      set(change.habit, change.day, !change.filled);
      last.set(undefined);
    },
  };
}
type Week = ReturnType<typeof createWeek>;

// ---------------------------------------------------------------------------------
// Look

const INK = "#24231f";
const GRAY = "#69665c";
const PAGE = "#f6f5f0";
const COLUMN = 480;
const CELL = { height: 64, gap: 6, round: 15 };
/** How long a day is held until it is full. */
const HOLD = 480;
const SETTLE = { stiffness: 300, damping: 34 };

const FOCUS: ViewStyle = { outlineWidth: 2, outlineColor: INK, outlineOffset: 2 };
const QUICK: ViewStyle = {
  transitionProperty: "colors, opacity, transform",
  transitionDuration: 200,
  transitionTimingFunction: "ease-out",
};
const NOTE: TextStyle = { fontSize: 13.5, lineHeight: 19, color: GRAY, fontVariant: ["tabular-nums"] };
const LETTER: TextStyle = { fontSize: 15, lineHeight: 20, fontWeight: "600", textAlign: "center" };

// ---------------------------------------------------------------------------------
// A day

function Day(props: { week: Week; habit: Habit; day: number }) {
  const { week, habit, day } = props;
  const filled = () => week.isFilled(habit, day);
  const ahead = day > week.today;
  /** How high the ink stands, from 0 to 1. */
  const level = createAnimatedValue(filled() ? 1 : 0);
  const held = signal(false);
  let byPointer = false;

  // Let go early, undone or done: the ink goes where the day says, from where it stands.
  effect(() => {
    const to = filled() ? 1 : 0;
    if (held()) return;
    // Stopped first, it turns round in this frame instead of rising to its end before it falls.
    level.stop();
    springTo(level, to, SETTLE);
  });

  const down = async () => {
    byPointer = true;
    held.set(true);
    level.stop();
    const to = filled() ? 0 : 1;
    const { finished } = await level.timing(to, { duration: HOLD, easing: "linear" });
    if (!finished || !held()) return;
    week.turn(habit, day);
    held.set(false);
  };
  const up = () => held.set(false);
  /** A press from a screen reader has no hold: it fills or empties the day at once. */
  const press = () => {
    if (!byPointer) week.turn(habit, day);
    byPointer = false;
  };

  const sunk = level.interpolate({ inputRange: [0, 1], outputRange: [CELL.height + 8, 0], extrapolate: "clamp" });
  const letter = DAYS[day][0];
  return (
    // The keyboard does not wait: Enter or Space fills or empties the day at once.
    <View
      style={{ flex: 1, scale: held() ? 0.96 : 1, ...QUICK }}
      captureKeys={["enter", "space"]}
      onKeyDown={(e) => !ahead && !e.repeat && (e.key === "Enter" || e.key === " ") && week.turn(habit, day)}
    >
      <Button
        accessibilityLabel={`${habit.name}, ${DAYS[day]}${day === week.today ? ", today" : ""}`}
        accessibilityHint={ahead ? undefined : "Hold to fill or empty the day"}
        accessibilityState={{ pressed: filled() }}
        disabled={ahead}
        onPressDown={down}
        onPressUp={up}
        onPress={press}
        style={{
          height: CELL.height,
          borderRadius: CELL.round,
          overflow: "hidden",
          backgroundColor: habit.glass,
          userSelect: "none",
          ...QUICK,
        }}
        focusVisibleStyle={FOCUS}
      >
        <Text style={{ ...LETTER, position: "absolute", left: 0, right: 0, top: 22, color: GRAY }}>{letter}</Text>
        {/* The ink carries the white letter; it moves against the ink, so it stays where the grey one is. */}
        <View style={{ position: "absolute", left: 0, right: 0, top: 0, height: CELL.height, translate: [0, sunk], pointerEvents: "none" }}>
          <View
            style={{
              position: "absolute",
              left: "-15%",
              width: "130%",
              top: -8,
              height: CELL.height + 24,
              borderTopLeftRadius: 60,
              borderTopRightRadius: 60,
              backgroundColor: habit.ink,
            }}
          />
          <View style={{ position: "absolute", left: 0, right: 0, top: 0, height: CELL.height, overflow: "hidden" }}>
            <Text
              accessibilityElementsHidden
              style={{ ...LETTER, position: "absolute", left: 0, right: 0, top: 22, color: "#ffffff", translate: [0, sunk.mul(-1)] }}
            >
              {letter}
            </Text>
          </View>
        </View>
        <View
          style={{
            position: "absolute",
            left: 0,
            right: 0,
            bottom: 10,
            alignItems: "center",
            pointerEvents: "none",
            opacity: day === week.today ? 1 : 0,
          }}
        >
          <View style={{ width: 5, height: 5, borderRadius: 2.5, backgroundColor: filled() ? "#ffffff" : habit.ink, ...QUICK }} />
        </View>
      </Button>
    </View>
  );
}

/** Closes the seams between seven filled days, from the day filled last outwards. */
function Band(props: { week: Week; habit: Habit }) {
  const { week, habit } = props;
  const whole = () => week.whole(habit);
  const from = () => (week.last()?.habit === habit ? week.last()!.day : 3);
  return (
    <View
      style={{ position: "absolute", left: 0, right: 0, top: 0, bottom: 0, flexDirection: "row", gap: CELL.gap, pointerEvents: "none" }}
    >
      {DAYS.map((_, i) => (
        <View style={{ flex: 1 }}>
          <If when={i < DAYS.length - 1}>
            <View
              style={{
                position: "absolute",
                right: -CELL.gap - CELL.round,
                width: CELL.gap + 2 * CELL.round,
                top: 0,
                bottom: 0,
                backgroundColor: habit.ink,
                scale: [1, whole() ? 1 : 0],
                transitionProperty: "transform",
                transitionDuration: whole() ? 260 : 140,
                transitionDelay: whole() ? 60 + Math.abs(i + 0.5 - from()) * 35 : 0,
                transitionTimingFunction: "cubic-bezier(0.2, 0.8, 0.2, 1)",
              }}
            />
          </If>
        </View>
      ))}
    </View>
  );
}

function HabitRow(props: { week: Week; habit: Habit }) {
  const { week, habit } = props;
  const note = () =>
    week.whole(habit)
      ? "The whole week"
      : week.count(habit) === 0
        ? "Any day is a good day"
        : week.count(habit) === 1
          ? "1 day"
          : `${week.count(habit)} days`;
  return (
    <View style={{ gap: 10 }}>
      <View style={{ flexDirection: "row", alignItems: "baseline", gap: 12 }}>
        <Text style={{ flex: 1, fontSize: 16.5, lineHeight: 22, fontWeight: "600", letterSpacing: -0.2, color: INK, numberOfLines: 1 }}>
          {habit.name}
        </Text>
        <Text style={{ ...NOTE, color: week.whole(habit) ? habit.ink : GRAY, fontWeight: week.whole(habit) ? "600" : "400" }}>
          {note()}
        </Text>
      </View>
      <View style={{ flexDirection: "row", gap: CELL.gap }}>
        {DAYS.map((_, day) => (
          <Day week={week} habit={habit} day={day} />
        ))}
        <Band week={week} habit={habit} />
      </View>
    </View>
  );
}

// ---------------------------------------------------------------------------------
// The page

function HabitWeek(props: { habits: Habit[]; today: number }) {
  const week = createWeek(props.habits, props.today);
  return (
    <View style={{ flex: 1, backgroundColor: PAGE }}>
      <Scroll
        style={{ flex: 1 }}
        scrollbar={false}
        contentStyle={{
          alignItems: "center",
          paddingHorizontal: 20,
          paddingTop: safeArea().top + 28,
          paddingBottom: safeArea().bottom + 100,
        }}
      >
        <View style={{ width: "100%", maxWidth: COLUMN - 40 }}>
          <Text style={{ ...NOTE, fontSize: 14 }}>2 to 8 November</Text>
          <Text role="header" style={{ marginTop: 2, fontSize: 30, lineHeight: 38, fontWeight: "600", letterSpacing: -0.9, color: INK }}>
            This week
          </Text>
          <Text style={{ ...NOTE, fontSize: 15, lineHeight: 21, marginTop: 4 }}>
            {week.total()} small things so far. Hold a day to fill it.
          </Text>
          <View style={{ marginTop: 30, gap: 34 }}>
            {week.habits.map((habit) => (
              <HabitRow week={week} habit={habit} />
            ))}
          </View>
        </View>
      </Scroll>
      <View
        style={{ position: "absolute", left: 0, right: 0, bottom: safeArea().bottom + 24, alignItems: "center", pointerEvents: "box-none" }}
      >
        <Button
          disabled={!week.last()}
          accessibilityLabel={week.last() ? `Undo ${DAYS[week.last()!.day]}, ${week.last()!.habit.name}` : "Undo"}
          onPress={week.undo}
          style={{
            height: 46,
            paddingHorizontal: 22,
            borderRadius: 23,
            justifyContent: "center",
            backgroundColor: "#ffffff",
            boxShadow: "0 0 0 1px rgba(50,45,30,0.06), 0 4px 14px rgba(50,45,30,0.12)",
            ...QUICK,
          }}
          activeStyle={{ scale: 0.97 }}
          disabledStyle={{ opacity: 0, translate: [0, 8] }}
          focusVisibleStyle={FOCUS}
        >
          <Text style={{ fontSize: 15.5, lineHeight: 21, fontWeight: "600", color: INK }}>Undo</Text>
        </Button>
      </View>
    </View>
  );
}

setColorScheme("light");
mount(() => <HabitWeek habits={HABITS} today={6} />);
