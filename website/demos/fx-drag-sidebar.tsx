// Inspired by Sidebar that collapses when you drag it by Sebastiano Guerriero: https://kitesmotion.com/a/sidebar-that-collapses-when-you-drag-it-319896
//
// The messages of a bicycle workshop, in a list that is dragged narrow until only
// the marks are left. One layout serves every width: the marks stand in a column of
// their own at the left and never move, the edge uncovers what is beside them.
//
// What to take: `rest`, which says where the edge comes to lie, with the widths above
// it; `Row` and `Mark`; and the `ResizablePanelGroup` in `App`.

import {
  Canvas,
  cleanup,
  computed,
  keymap,
  LayoutAnimation,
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
import { Button, Input, ResizablePanel, ResizablePanelGroup, Tooltip } from "nsh/base";

const INK = "#231c2e";
const MUTED = "#675e73";
const SIDE = "#f4f1f7";
const LINE = "#e2dce9";
const ACCENT = "#6a3fb5";
const FOCUS = "focus-visible:outline-2 focus-visible:outline-offset-[-2px] focus-visible:outline-[#6a3fb5]";

/** Only the marks. */
const RAIL = 72;
/** The least width at which names can be read. */
const NAMES = 184;
/** From here on there is room for the time as well. */
const TIMES = 248;
/** Below this the names give way to the marks alone; let go here, the sidebar closes to the rail. */
const HALFWAY = 150;
/** What one press of an arrow key on the edge moves it by. */
const KEY_STEP = 10;

/** Line icons in a box of 20 points. */
const ICONS = {
  "arrow-up": "M10 16V4M5 9 10 4 15 9",
  sidebar: "M6 4H14A3 3 0 0 1 17 7V13A3 3 0 0 1 14 16H6A3 3 0 0 1 3 13V7A3 3 0 0 1 6 4ZM8 4V16",
};
type IconName = keyof typeof ICONS;

function Icon(props: { name: IconName; size: number; tint: string; weight?: number }) {
  return (
    <Canvas
      style={{ pointerEvents: "none", width: props.size, height: props.size }}
      draw={(cx, { width }) => {
        cx.scale(width / 20, width / 20);
        cx.strokeStyle = props.tint;
        cx.lineWidth = props.weight ?? 1.6;
        cx.lineCap = cx.lineJoin = "round";
        cx.stroke(new Path2D(ICONS[props.name]));
      }}
    />
  );
}

/** Where an edge let go at `to` comes to rest, having started from `from`. */
function rest(from: number, to: number, last: number, most: number): number {
  const byKey = Math.abs(to - from) <= KEY_STEP;
  if (byKey && from === RAIL) return last;
  if (byKey && to < NAMES) return RAIL;
  if (to < HALFWAY) return RAIL;
  return Math.min(Math.max(to, NAMES), most);
}

interface Message {
  text: string;
  mine?: boolean;
}

interface Thread {
  id: string;
  name: string;
  about: string;
  time: string;
  unread: boolean;
  messages: Message[];
}

const THREADS: Thread[] = [
  {
    id: "a",
    name: "Ines Moreau",
    about: "Touring bike, rear wheel",
    time: "10:42",
    unread: true,
    messages: [
      { text: "Hello! Is the rear wheel done? I would like to ride on Saturday." },
      { text: "The new rim arrived this morning. We build the wheel today.", mine: true },
      { text: "Lovely. Could you look at the brake pads while it is apart?" },
    ],
  },
  {
    id: "b",
    name: "Theo Lindqvist",
    about: "City bike, yearly service",
    time: "10:15",
    unread: false,
    messages: [
      { text: "Good morning! I left my bike with you on Tuesday for its yearly service. Is there anything you found?" },
      { text: "Good morning. The brakes and the lights are fine. We are still looking at the chain.", mine: true },
      { text: "All right, do what it needs." },
      { text: "Your bike is ready. The chain was worn, so we replaced it: $64 in all.", mine: true },
      { text: "Great, I will pick it up after work." },
    ],
  },
  {
    id: "c",
    name: "Rosa Okafor",
    about: "Cargo bike, battery",
    time: "9:58",
    unread: true,
    messages: [{ text: "The battery shows two bars, then goes out on the hill by the mill." }, { text: "Can I bring it in today?" }],
  },
  {
    id: "d",
    name: "Alexandra Papadopoulou-Whitfield",
    about: "Folding bike, hinge",
    time: "9:20",
    unread: false,
    messages: [
      { text: "Here is a question about the hinge: how tight should it be?" },
      { text: "It should close with one firm push. If it takes two hands, bring it by.", mine: true },
    ],
  },
  {
    id: "e",
    name: "Jonas Weber",
    about: "Road bike, gears",
    time: "Yesterday",
    unread: false,
    messages: [
      { text: "It skips in the third gear again." },
      { text: "Then the hanger is bent. It takes ten minutes, come any time.", mine: true },
    ],
  },
  {
    id: "f",
    name: "Mei Tanaka",
    about: "Child's bike, new tyres",
    time: "Yesterday",
    unread: false,
    messages: [{ text: "Do you have 16 inch tyres in red?" }, { text: "In red and in blue, $18 each.", mine: true }],
  },
  {
    id: "g",
    name: "Karim Haddad",
    about: "Mountain bike, fork",
    time: "Monday",
    unread: false,
    messages: [{ text: "The fork is back from its service and holds pressure.", mine: true }, { text: "Thank you, that was quick." }],
  },
  {
    id: "h",
    name: "Lucia Ferrante",
    about: "City bike, lock",
    time: "Monday",
    unread: false,
    messages: [
      { text: "I lost the key of my lock. Can you cut it off?" },
      { text: "Yes, if you bring the receipt of the bike.", mine: true },
    ],
  },
];

const initials = (name: string) => name.split(/[\s-]/).map((part) => part[0]).slice(0, 2).join("");

function Mark(props: { thread: Thread; chosen: boolean }) {
  return (
    <View style={{ width: 40, height: 40 }}>
      <View
        style={{
          width: 40,
          height: 40,
          borderRadius: 13,
          alignItems: "center",
          justifyContent: "center",
          backgroundColor: props.chosen ? "#ffffff" : "#ddd3ec",
        }}
      >
        <Text style={{ fontSize: 14, lineHeight: 20, fontWeight: "600", color: "#46296f" }}>{initials(props.thread.name)}</Text>
      </View>
      <If when={props.thread.unread}>
        <View
          style={{
            position: "absolute",
            top: -3,
            right: -3,
            width: 13,
            height: 13,
            borderRadius: 7,
            borderWidth: 2,
            borderColor: SIDE,
            backgroundColor: ACCENT,
          }}
        />
      </If>
    </View>
  );
}

function Row(props: { thread: Thread; chosen: boolean; names: boolean; times: boolean; onPress: () => void }) {
  const last = () => props.thread.messages[props.thread.messages.length - 1];
  const fade = "transition-opacity duration-100";
  return (
    <Button
      onPress={props.onPress}
      accessibilityLabel={`${props.thread.name}, ${props.thread.about}${props.thread.unread ? ", unread" : ""}`}
      accessibilityState={{ pressed: props.chosen }}
      tooltip={
        <Tooltip placement="right" offset={10} disabled={props.names} class="rounded-lg bg-[#231c2e] px-2.5 py-1.5">
          <Text style={{ fontSize: 13, lineHeight: 18, color: "#ffffff" }}>{props.thread.name}</Text>
        </Tooltip>
      }
      class={`flex-row items-center rounded-2xl ${props.chosen ? "bg-[#e4dbf1]" : "hover:bg-[#ebe5f2] active:bg-[#e0d8ea]"} ${FOCUS}`}
      style={{ height: 60, marginHorizontal: 8, paddingLeft: 8, overflow: "hidden", cursor: "pointer" }}
    >
      <Mark thread={props.thread} chosen={props.chosen} />
      <View class={fade} style={{ flex: 1, minWidth: HALFWAY - RAIL - 18, marginLeft: 12, marginRight: 10, opacity: props.names ? 1 : 0 }}>
        <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
          <Text
            style={{ flex: 1, numberOfLines: 1, fontSize: 15, lineHeight: 21, fontWeight: props.thread.unread ? "600" : "400", color: INK }}
          >
            {props.thread.name}
          </Text>
          <If when={props.times}>
            <Text style={{ fontSize: 12, lineHeight: 18, color: MUTED }}>{props.thread.time}</Text>
          </If>
        </View>
        <Text style={{ numberOfLines: 1, fontSize: 13, lineHeight: 19, color: MUTED }}>
          {props.times ? `${last().mine ? "You: " : ""}${last().text}` : props.thread.about}
        </Text>
      </View>
    </Button>
  );
}

function Conversation(props: { thread: Thread; draft: string; onDraft: (text: string) => void; onSend: () => void }) {
  return (
    <View style={{ flex: 1 }}>
      <View style={{ height: 64, paddingHorizontal: 20, justifyContent: "center", borderBottomWidth: 1, borderBottomColor: LINE }}>
        <Text role="header" style={{ numberOfLines: 1, fontSize: 16, lineHeight: 22, fontWeight: "600", color: INK }}>
          {props.thread.name}
        </Text>
        <Text style={{ numberOfLines: 1, fontSize: 13, lineHeight: 18, color: MUTED }}>{props.thread.about}</Text>
      </View>
      <Scroll style={{ flex: 1 }} contentStyle={{ flexGrow: 1, justifyContent: "flex-end", padding: 20, gap: 8 }}>
        <Each of={props.thread.messages}>
          {(message: () => Message) => (
            <View
              style={{
                alignSelf: message().mine ? "flex-end" : "flex-start",
                maxWidth: 380,
                paddingHorizontal: 14,
                paddingVertical: 9,
                borderRadius: 18,
                backgroundColor: message().mine ? ACCENT : "#efebf3",
              }}
            >
              <Text style={{ fontSize: 15, lineHeight: 22, color: message().mine ? "#ffffff" : INK }}>{message().text}</Text>
            </View>
          )}
        </Each>
      </Scroll>
      <View
        style={{
          flexDirection: "row",
          alignItems: "center",
          gap: 8,
          margin: 16,
          marginTop: 0,
          paddingLeft: 16,
          paddingRight: 4,
          height: 48,
          borderRadius: 24,
          borderWidth: 1,
          borderColor: "#cdc4d8",
        }}
      >
        <Input
          value={props.draft}
          onChange={({ value }) => props.onDraft(value)}
          onSubmit={props.onSend}
          submitBehavior="submit"
          returnKeyType="send"
          placeholder="Reply"
          accessibilityLabel={`Reply to ${props.thread.name}`}
          style={{ flex: 1, height: 40, fontSize: 16, color: INK, placeholderColor: "#71687d" }}
        />
        <Button
          disabled={!props.draft.trim()}
          onPress={props.onSend}
          accessibilityLabel="Send"
          class={`size-[38px] items-center justify-center rounded-full ${props.draft.trim() ? "bg-[#6a3fb5] hover:bg-[#5b34a0] active:bg-[#4c2a88]" : "bg-[#efebf3]"} ${FOCUS}`}
          style={{ cursor: props.draft.trim() ? "pointer" : "default" }}
        >
          <Icon name="arrow-up" size={18} weight={2} tint={props.draft.trim() ? "#ffffff" : "#857b91"} />
        </Button>
      </View>
    </View>
  );
}

function App() {
  setColorScheme("light");
  const threads = signal(THREADS);
  const chosen = signal("b");
  const drafts = signal<Record<string, string>>({});
  const thread = computed(() => threads().find((t) => t.id === chosen())!);

  /** On a phone the open list covers the conversation up to a strip as wide as the rail. */
  const phone = () => windowSize().width < 600;
  const most = () => (phone() ? windowSize().width - RAIL : 360);
  const width = signal(phone() ? RAIL : 288);
  /** How wide it was when it was last open. */
  const open = signal(288);
  /** The width under the finger, known here only as what there is room for. */
  const names = signal(!phone());
  const times = signal(!phone());

  const settle = (to: number, animated: boolean) => {
    if (animated && !reduceMotion())
      LayoutAnimation.configureNext({ duration: 200, update: { type: "bezier", bezier: [0.2, 0.7, 0.2, 1] } });
    width.set(to);
    if (to > RAIL) open.set(to);
  };
  const reopened = () => (phone() ? most() : Math.min(open(), most()));
  const toggle = (animated: boolean) => settle(width() === RAIL ? reopened() : RAIL, animated);
  let soon: ReturnType<typeof setTimeout> | undefined;
  cleanup(() => clearTimeout(soon));
  const letGo = (size: number) => {
    let to = rest(width(), size, reopened(), most());
    if (phone() && to > RAIL) to = most();
    // First where the finger left it, so that going back to the same width is a change too.
    width.set(size);
    clearTimeout(soon);
    soon = setTimeout(() => settle(to, Math.abs(to - size) > 1), 0);
  };
  cleanup(keymap.bind("mod+b", () => toggle(false)));

  const choose = (id: string) => {
    chosen.set(id);
    threads.set(threads().map((t) => (t.id === id ? { ...t, unread: false } : t)));
    if (phone() && width() > RAIL) toggle(true);
  };
  const send = () => {
    const text = (drafts()[chosen()] ?? "").trim();
    if (!text) return;
    threads.set(threads().map((t) => (t.id === chosen() ? { ...t, time: "Now", messages: [...t.messages, { text, mine: true }] } : t)));
    drafts.set({ ...drafts(), [chosen()]: "" });
  };

  return (
    <View style={{ flex: 1, backgroundColor: "#ffffff" }}>
      <ResizablePanelGroup
        axis="horizontal"
        handleAccessibilityLabel="Width of the list in points"
        handleClass="bg-[#e2dce9] group-focus-visible:bg-[#6a3fb5] group-active:bg-[#6a3fb5] transition-colors duration-100"
        handleThumbClass="h-9 w-[5px] rounded-full bg-[#b9aec6] transition duration-100 group-hover:bg-[#6a3fb5] group-active:bg-[#6a3fb5] group-active:scale-y-125"
      >
        <ResizablePanel
          size={width()}
          minSize={RAIL}
          maxSize={most()}
          fixed
          onResize={({ size }) => letGo(size)}
          style={{ backgroundColor: SIDE, overflow: "hidden" }}
        >
          <View
            style={{ flex: 1 }}
            onLayout={(e) => {
              names.set(e.bounds.size.width >= HALFWAY);
              times.set(e.bounds.size.width >= TIMES);
            }}
          >
            <View style={{ height: 64, flexDirection: "row", alignItems: "center", paddingLeft: 16 }}>
              <Button
                onPress={() => toggle(true)}
                accessibilityLabel={width() === RAIL ? "Open the list" : "Close the list"}
                class={`size-10 items-center justify-center rounded-xl hover:bg-[#e6dfee] active:bg-[#dad1e5] ${FOCUS}`}
                style={{ cursor: "pointer" }}
              >
                <Icon name="sidebar" size={20} tint={INK} weight={1.7} />
              </Button>
              <Text
                role="header"
                class="transition-opacity duration-100"
                style={{
                  marginLeft: 12,
                  width: 110,
                  fontSize: 17,
                  lineHeight: 24,
                  fontWeight: "700",
                  color: INK,
                  opacity: names() ? 1 : 0,
                }}
              >
                Messages
              </Text>
            </View>
            <Scroll style={{ flex: 1 }} scrollbar={false} contentStyle={{ paddingBottom: 12, gap: 2 }}>
              <Each of={threads()} key={(t: Thread) => t.id}>
                {(t: () => Thread) => (
                  <Row thread={t()} chosen={t().id === chosen()} names={names()} times={times()} onPress={() => choose(t().id)} />
                )}
              </Each>
            </Scroll>
          </View>
        </ResizablePanel>
        <ResizablePanel minSize={RAIL} style={{ overflow: "hidden", backgroundColor: "#ffffff" }}>
          {/* Never squeezed: on a phone the list pushes it aside. */}
          <View style={{ flex: 1, minWidth: Math.min(windowSize().width - RAIL, 340) }}>
            <Conversation
              thread={thread()}
              draft={drafts()[chosen()] ?? ""}
              onDraft={(text) => drafts.set({ ...drafts(), [chosen()]: text })}
              onSend={send}
            />
          </View>
        </ResizablePanel>
      </ResizablePanelGroup>
    </View>
  );
}

mount(App);
