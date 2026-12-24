// Inspired by Agent question cards above the chat box by Mikk Martin: https://kitesmotion.com/a/agent-question-cards-above-the-chat-box-641568
//
// What an assistant still has to know, asked as one sentence with blanks. It asks for
// one blank at a time, the chosen words move into the sentence, and the sentence is what
// gets sent. A blank can also be filled by typing, and pressed again to change it.
//
// What to take: `Brief` with its types. It is given the blanks and the answers, and says
// what was chosen. `read` shows how a typed line can fill several blanks at once.

import {
  announce,
  Canvas,
  cleanup,
  computed,
  createAnimatedValue,
  type JSX,
  LayoutAnimation,
  type LayoutAnimationAnimation,
  mount,
  Path2D,
  reduceMotion,
  Scroll,
  setColorScheme,
  signal,
  Text,
  View,
  windowSize,
} from "nsh";
import { Button, Input } from "nsh/base";

const INK = "#25221c";
const MUTED = "#6a6459";
const PAGE = "#faf8f4";
const EDGE = "#e3ded3";
const ACCENT = "#9c3d1a";
const FOCUS = "focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-[#9c3d1a]";
const GLIDE: LayoutAnimationAnimation = { type: "bezier", bezier: [0.2, 0.7, 0.2, 1], duration: 220 };

/** An arrow up, in a box of 20 points. */
function ArrowUp(props: { size: number; tint: string }) {
  return (
    <Canvas
      style={{ pointerEvents: "none", width: props.size, height: props.size }}
      draw={(cx, { width }) => {
        cx.scale(width / 20, width / 20);
        cx.strokeStyle = props.tint;
        cx.lineWidth = 2;
        cx.lineCap = cx.lineJoin = "round";
        cx.stroke(new Path2D("M10 16V4M5 9 10 4 15 9"));
      }}
    />
  );
}

/** Comes in with a short fade. The words that move in from elsewhere do not: they are seen all the way. */
function Appear(props: { children: JSX.Element }) {
  const shown = createAnimatedValue(reduceMotion() ? 1 : 0);
  if (!reduceMotion()) shown.timing(1, { duration: 160, delay: 50, easing: "easeOut" });
  return <View style={{ opacity: shown }}>{props.children}</View>;
}

export interface Answer {
  /** The words as they stand in the sentence. */
  words: string;
  /** What they mean; null: anything goes. */
  value: string | number | null;
}

export interface Blank {
  id: string;
  /** What stands before the blank in the sentence. */
  before: string;
  /** What the agent asks, and what the open blank says. */
  question: string;
  short: string;
  options: Answer[];
}

export type Answers = Record<string, Answer | undefined>;

export interface BriefProps {
  blanks: Blank[];
  answers: Answers;
  /** The blank being asked for; null once all are filled. */
  current: string | null;
  submitLabel: string;
  onAnswer: (blank: string, answer: Answer) => void;
  /** A filled blank was pressed, to be asked again. */
  onReopen: (blank: string) => void;
  onSubmit: () => void;
}

export function Brief(props: BriefProps) {
  const asked = () => props.blanks.find((b) => b.id === props.current);
  /** What else the open blank could say. */
  const choices = () => (asked()?.options ?? []).filter((option) => option.words !== props.answers[asked()?.id ?? ""]?.words);
  /** Where the keyboard goes once a choice is gone from under it. */
  let first: { focus(): void } | undefined;
  const lead = () => setTimeout(() => first?.focus(), 0);

  return (
    <View style={{ padding: 18, gap: 14 }}>
      <View
        role="group"
        accessibilityLabel="Your request"
        style={{ flexDirection: "row", flexWrap: "wrap", alignItems: "center", columnGap: 8, rowGap: 4 }}
      >
        <Each of={props.blanks}>
          {(blank: () => Blank) => {
            const answer = () => props.answers[blank().id];
            const open = () => props.current === blank().id;
            return (
              <>
                <Text style={{ fontSize: 19, lineHeight: 34, color: INK }}>{blank().before}</Text>
                <Button
                  onPress={() => {
                    props.onReopen(blank().id);
                    lead();
                  }}
                  accessibilityLabel={answer() ? `${blank().question} ${answer()?.words}. Change` : blank().question}
                  class={`-mx-1.5 rounded-lg px-1.5 transition-colors duration-100 ${open() ? "bg-[#f8ebe3]" : "hover:bg-[#f3efe7] active:bg-[#ebe5d9]"} ${FOCUS}`}
                  style={{ height: 34, justifyContent: "center", cursor: "pointer" }}
                >
                  <If when={answer() !== undefined}>
                    <View sharedElement={`${blank().id}-${answer()?.words}`} sharedTransition={GLIDE} style={{ pointerEvents: "none" }}>
                      <Text style={{ fontSize: 19, lineHeight: 30, fontWeight: "600", color: open() ? ACCENT : INK }}>
                        {answer()?.words}
                      </Text>
                    </View>
                  </If>
                  <If when={answer() === undefined}>
                    <Text style={{ fontSize: 19, lineHeight: 30, color: open() ? ACCENT : MUTED }}>{blank().short}</Text>
                  </If>
                  <View
                    style={{
                      position: "absolute",
                      left: 6,
                      right: 6,
                      bottom: 2,
                      height: 1.5,
                      backgroundColor: open() ? ACCENT : "#cdc5b6",
                    }}
                  />
                </Button>
              </>
            );
          }}
        </Each>
      </View>
      <If when={asked() !== undefined}>
        <View role="group" accessibilityLabel={asked()?.question} style={{ flexDirection: "row", flexWrap: "wrap", gap: 8 }}>
          <Each
            of={choices().map((option, i) => ({ option, i, blank: asked()?.id ?? "" }))}
            key={(it: { option: Answer; i: number; blank: string }) => `${it.blank}-${it.option.words}`}
          >
            {(it: () => { option: Answer; i: number; blank: string }) => (
              <Appear>
                <Button
                  ref={(button) => it().i === 0 && (first = button)}
                  onPress={() => {
                    props.onAnswer(it().blank, it().option);
                    lead();
                  }}
                  class={`justify-center rounded-full px-4 hover:bg-[#f8ebe3] active:bg-[#f0dccf] active:scale-97 transition duration-100 ${FOCUS}`}
                  style={{ height: 40, borderWidth: 1, borderColor: "#cfc7b8", cursor: "pointer" }}
                >
                  <View sharedElement={`${it().blank}-${it().option.words}`} sharedTransition={GLIDE} style={{ pointerEvents: "none" }}>
                    <Text style={{ fontSize: 15, lineHeight: 22, color: INK }}>{it().option.words}</Text>
                  </View>
                </Button>
              </Appear>
            )}
          </Each>
        </View>
      </If>
      <If when={asked() === undefined}>
        <Appear>
          <Button
            ref={(button) => (first = button)}
            onPress={props.onSubmit}
            class={`self-start justify-center rounded-full bg-[#25221c] px-5 hover:bg-[#3b372e] active:bg-black active:scale-97 transition duration-100 ${FOCUS}`}
            style={{ height: 40, cursor: "pointer" }}
          >
            <Text style={{ fontSize: 15, lineHeight: 22, fontWeight: "600", color: "#ffffff" }}>{props.submitLabel}</Text>
          </Button>
        </Appear>
      </If>
    </View>
  );
}

// The page: an assistant that finds a table for a team.

const DAYS = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday"];
const day = (name: string): Answer => ({ words: name, value: name });
const people = (n: number): Answer => ({ words: `${n} people`, value: n });
const price = (n: number): Answer => ({ words: `$${n} each or less`, value: n });

const BLANKS: Blank[] = [
  {
    id: "day",
    before: "Dinner on",
    question: "Which day?",
    short: "which day?",
    options: [...["Tuesday", "Wednesday", "Thursday"].map(day), { words: "any weekday", value: null }],
  },
  { id: "people", before: "for", question: "How many people?", short: "how many?", options: [6, 10, 16].map(people) },
  {
    id: "price",
    before: "at",
    question: "What price?",
    short: "what price?",
    options: [...[25, 40, 60].map(price), { words: "any price", value: null }],
  },
];

interface Place {
  name: string;
  area: string;
  price: number;
  most: number;
  closed: string;
  time: string;
}

const PLACES: Place[] = [
  { name: "Pellwick Noodles", area: "Harbour Street", price: 22, most: 10, closed: "Monday", time: "6:30 pm" },
  { name: "Brindlemoor Table", area: "Mill Lane", price: 38, most: 12, closed: "Tuesday", time: "7:00 pm" },
  { name: "The Ostrell Room", area: "Old Brewery Yard", price: 45, most: 30, closed: "Monday", time: "7:30 pm" },
  { name: "Zafferin House", area: "Orchard Hill", price: 34, most: 24, closed: "Wednesday", time: "6:00 pm" },
  { name: "Corvane Grill", area: "Ferry Quarter", price: 58, most: 18, closed: "Thursday", time: "8:00 pm" },
];

const fits = (answers: Answers) => {
  const { day, people, price } = answers;
  return PLACES.filter(
    (p) =>
      (!day?.value || p.closed !== day.value) &&
      (!people?.value || p.most >= Number(people.value)) &&
      (!price?.value || p.price <= Number(price.value)),
  );
};
/** Stands for the service: it takes a moment to answer. */
const search = (answers: Answers) => new Promise<Place[]>((answer) => setTimeout(() => answer(fits(answers)), 1100));

/** What a typed line says about the blanks: "Thursday for 10" fills two. */
function read(line: string, current: string | null): Answers {
  const found: Answers = {};
  let rest = line.toLowerCase();
  const name = DAYS.find((d) => rest.includes(d.toLowerCase().slice(0, 3)));
  if (name) found.day = day(name);
  const cost = rest.match(/\$\s*(\d+)|(\d+)\s*(?:dollars|each|per)/) ?? (current === "price" ? rest.match(/(\d+)/) : null);
  if (cost) {
    found.price = price(Number(cost[1] ?? cost[2]));
    rest = rest.replace(cost[0], "");
  }
  const heads = rest.match(/\d+/);
  if (heads && Number(heads[0]) > 0) found.people = people(Number(heads[0]));
  const any = BLANKS.find((b) => b.id === current)?.options.find((o) => o.value === null);
  if (current && any && !Object.keys(found).length && /\bany/.test(rest)) found[current] = any;
  return found;
}

type Phase = "asking" | "looking" | "done";

function App() {
  setColorScheme("light");
  const answers = signal<Answers>({});
  const current = signal<string | null>("day");
  const phase = signal<Phase>("asking");
  const places = signal<Place[]>([]);
  const line = signal("");
  const puzzled = signal(false);
  let change: { focus(): void } | undefined;
  let scroller: { scrollToEnd(options?: { animated?: boolean }): void } | undefined;

  const next = (a: Answers) => BLANKS.find((b) => !a[b.id])?.id ?? null;
  const said = computed(() => BLANKS.map((b) => `${b.before} ${answers()[b.id]?.words ?? "…"}`).join(" "));

  const settle = (leave = 60) => {
    if (reduceMotion()) return;
    LayoutAnimation.configureNext({
      duration: 220,
      update: { type: "bezier", bezier: [0.2, 0.7, 0.2, 1] },
      delete: { type: "linear", property: "opacity", duration: leave },
    });
  };
  const fill = (found: Answers) => {
    settle();
    const all = { ...answers(), ...found };
    answers.set(all);
    current.set(next(all));
    puzzled.set(false);
    phase.set("asking");
    announce(BLANKS.find((b) => b.id === current())?.question ?? `${said()}. Ready`);
  };
  const reopen = (blank: string | null) => {
    // Pressed again, an answer stays as it was.
    if (blank !== null && blank === current() && answers()[blank]) blank = next(answers());
    asked++;
    settle();
    phase.set("asking");
    current.set(blank);
  };

  /** Which search is waited for: a change to the brief drops the last. */
  let asked = 0;
  cleanup(() => asked++);
  const submit = async () => {
    const mine = ++asked;
    // The panel closes over what it held.
    settle(1);
    phase.set("looking");
    announce("Looking for places");
    setTimeout(() => change?.focus(), 0);
    const found = await search(answers());
    if (mine !== asked) return;
    settle();
    places.set(found);
    phase.set("done");
    announce(found.length ? `${found.length} ${found.length === 1 ? "place fits" : "places fit"}` : "Nothing fits");
    setTimeout(() => scroller?.scrollToEnd({ animated: !reduceMotion() }), 0);
  };
  /** Nothing is typed, and the sentence is whole: the round button sends it. */
  const ready = () => phase() === "asking" && !current();
  const sendable = () => line().trim() !== "" || ready();
  const send = () => {
    const text = line().trim();
    if (!text) return void (ready() && submit());
    const found = read(text, phase() === "asking" ? current() : null);
    if (!Object.keys(found).length) return puzzled.set(true);
    asked++;
    line.set("");
    fill(found);
  };

  /** The one thing that, let go, would find a place. */
  const hurdles = () => BLANKS.filter((b) => answers()[b.id]?.value && fits({ ...answers(), [b.id]: undefined }).length);
  const placeholder = () =>
    phase() !== "asking"
      ? "Change the day, the number or the price"
      : current()
        ? "Or say it your way: Friday for 12"
        : "Anything to change?";
  const say = { fontSize: 16, lineHeight: 25, color: INK } as const;
  const bubble = {
    alignSelf: "flex-end",
    maxWidth: "86%",
    borderRadius: 20,
    paddingHorizontal: 16,
    paddingVertical: 10,
    backgroundColor: "#ece6da",
  } as const;

  return (
    <View style={{ flex: 1, alignItems: "center", backgroundColor: PAGE }}>
      <View style={{ flex: 1, width: Math.min(windowSize().width, 640) }}>
        <Scroll ref={(it) => (scroller = it)} style={{ flex: 1 }} contentStyle={{ padding: 20, paddingTop: 28, gap: 18 }}>
          <View style={bubble}>
            <Text style={say}>Can you find somewhere for the team dinner next week?</Text>
          </View>
          <Text style={say}>Happy to. Three things first, so that I only show you places that work.</Text>
          <If when={phase() !== "asking"}>
            <Appear>
              <View style={{ alignItems: "flex-end", gap: 2 }}>
                <View style={bubble}>
                  <Text style={say}>{said()}</Text>
                </View>
                <Button
                  ref={(button) => (change = button)}
                  onPress={() => reopen(null)}
                  class={`h-8 justify-center rounded-lg px-2 hover:bg-[#f0ebe0] active:bg-[#e6dfd1] ${FOCUS}`}
                  style={{ cursor: "pointer" }}
                >
                  <Text style={{ fontSize: 14, lineHeight: 20, color: MUTED }}>Change</Text>
                </Button>
              </View>
            </Appear>
          </If>
          <If when={phase() === "looking"}>
            <Appear><Text style={{ ...say, color: MUTED }}>Looking for tables…</Text></Appear>
          </If>
          <If when={phase() === "done" && places().length > 0}>
            <Appear>
              <View style={{ gap: 10 }}>
                <Text style={say}>{places().length === 1 ? "One place fits." : `${places().length} places fit.`}</Text>
                <View style={{ borderRadius: 16, backgroundColor: "#ffffff", boxShadow: `0 0 0 1px ${EDGE}` }}>
                  <Each of={places().map((place, i) => ({ place, i }))}>
                    {(it: () => { place: Place; i: number }) => (
                      <View
                        style={{
                          flexDirection: "row",
                          alignItems: "center",
                          gap: 12,
                          marginHorizontal: 16,
                          minHeight: 62,
                          borderTopWidth: it().i ? 1 : 0,
                          borderColor: EDGE,
                        }}
                      >
                        <View style={{ flex: 1 }}>
                          <Text style={{ fontSize: 16, lineHeight: 23, fontWeight: "600", color: INK }}>{it().place.name}</Text>
                          <Text style={{ fontSize: 14, lineHeight: 20, color: MUTED }}>{it().place.area}</Text>
                        </View>
                        <View style={{ alignItems: "flex-end" }}>
                          <Text style={{ fontSize: 15, lineHeight: 23, color: INK }}>{`$${it().place.price} each`}</Text>
                          <Text style={{ fontSize: 14, lineHeight: 20, color: MUTED }}>{`from ${it().place.time}`}</Text>
                        </View>
                      </View>
                    )}
                  </Each>
                </View>
              </View>
            </Appear>
          </If>
          <If when={phase() === "done" && places().length === 0}>
            <Appear>
              <View style={{ gap: 10 }}>
                <Text style={say}>
                  {hurdles().length
                    ? "Nothing fits all three. Changing one of these would help:"
                    : "Nothing fits that. Try fewer people or another price."}
                </Text>
                <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 8 }}>
                  <Each of={hurdles().length ? hurdles() : BLANKS.slice(1)}>
                    {(blank: () => Blank) => (
                      <Button
                        onPress={() => reopen(blank().id)}
                        class={`justify-center rounded-full px-4 hover:bg-[#f8ebe3] active:bg-[#f0dccf] ${FOCUS}`}
                        style={{ height: 40, borderWidth: 1, borderColor: "#cfc7b8", backgroundColor: "#ffffff", cursor: "pointer" }}
                      >
                        <Text style={{ fontSize: 15, lineHeight: 22, color: INK }}>{answers()[blank().id]?.words}</Text>
                      </Button>
                    )}
                  </Each>
                </View>
              </View>
            </Appear>
          </If>
        </Scroll>
        <View
          style={{
            margin: 12,
            marginTop: 0,
            borderRadius: 24,
            backgroundColor: "#ffffff",
            boxShadow: `0 0 0 1px ${EDGE}, 0 8px 28px rgba(60,48,24,0.08)`,
          }}
        >
          <If when={phase() === "asking"}>
            <Brief
              blanks={BLANKS}
              answers={answers()}
              current={current()}
              submitLabel="Look for places"
              onAnswer={(blank, answer) => fill({ [blank]: answer })}
              onReopen={reopen}
              onSubmit={() => void submit()}
            />
            <View style={{ height: 1, marginHorizontal: 18, backgroundColor: EDGE }} />
          </If>
          <If when={puzzled()}>
            <Text style={{ paddingHorizontal: 18, paddingTop: 12, fontSize: 14, lineHeight: 20, color: ACCENT }}>
              I can use a day, a number of people or a price, such as Friday for 12
            </Text>
          </If>
          <View style={{ flexDirection: "row", alignItems: "center", paddingLeft: 18, paddingRight: 8, height: 56, gap: 8 }}>
            <Input
              value={line()}
              onChange={({ value }) => {
                line.set(value);
                puzzled.set(false);
              }}
              onSubmit={send}
              submitBehavior="submit"
              returnKeyType="send"
              placeholder={placeholder()}
              accessibilityLabel="Message"
              style={{ flex: 1, height: 40, fontSize: 16, color: INK, placeholderColor: "#767064" }}
            />
            <Button
              disabled={!sendable()}
              onPress={send}
              accessibilityLabel={line().trim() || !ready() ? "Send" : "Look for places"}
              class={`size-10 items-center justify-center rounded-full transition-colors duration-100 ${sendable() ? "bg-[#25221c] hover:bg-[#3b372e] active:bg-black" : "bg-[#efeae0]"} ${FOCUS}`}
              style={{ cursor: sendable() ? "pointer" : "default" }}
            >
              <ArrowUp size={18} tint={sendable() ? "#ffffff" : "#8b8475"} />
            </Button>
          </View>
        </View>
      </View>
    </View>
  );
}

mount(App);
