// Inspired by Asset table that files rows into folders by Divan Raj: https://kitesmotion.com/a/asset-table-that-files-rows-into-folders-303798
//
// A month's receipts, sorted into categories. Tick some and drag them onto a
// category, press it, or use its number key; the whole selection goes along,
// and every move can be undone.
//
// What to take: `Tray` is a category that rows are dropped on, `Row` a row that
// can be dragged, ticked or reached by key. `App` keeps the selection and the
// undo.
import {
  announce,
  computed,
  createAnimatedValue,
  Image,
  LayoutAnimation,
  mount,
  reduceMotion,
  Scroll,
  setColorScheme,
  signal,
  Text,
  View,
  windowSize,
} from "nsh";
import { Button, Checkbox } from "nsh/base";

const INK = "#1c1b22";
const MUTED = "#65626d";
const RULE = "#e8e6ec";
const ACCENT = "#4338a8";
const FOCUS = "focus-visible:outline-2 focus-visible:outline-offset-[-2px] focus-visible:outline-[#4338a8]";

interface Receipt {
  id: string;
  from: string;
  day: string;
  /** In cents, so that sums stay exact. */
  cents: number;
  /** The category it is filed under, or null while it waits. */
  tray: string | null;
}

interface Category {
  id: string;
  name: string;
  tint: string;
  wash: string;
}

const money = (cents: number) => `$${(cents / 100).toFixed(2).replace(/\B(?=(\d{3})+(?!\d))/g, ",")}`;
const count = (n: number) => `${n} ${n === 1 ? "receipt" : "receipts"}`;
const sum = (receipts: Receipt[]) => receipts.reduce((all, r) => all + r.cents, 0);

const SLIP = { width: 176, height: 54 };

const CHECK = `data:image/svg+xml,${encodeURIComponent(
  '<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20" viewBox="0 0 20 20"><path d="M4.5 10.5 8.5 14 15.5 6" fill="none" stroke="#000" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round"/></svg>',
)}`;
const CheckMark = () => <Image src={CHECK} style={{ pointerEvents: "none", width: 16, height: 16, tintColor: "#ffffff" }} />;

/** A few paper slips on top of each other: what is being moved, however many. */
function Slips(props: { receipts: Receipt[] }) {
  return (
    <View style={{ width: SLIP.width + 6, height: SLIP.height + 10 }}>
      <Each of={[2, 1, 0].filter((i) => i < props.receipts.length)}>
        {(i: () => number) => (
          <View
            style={{
              position: "absolute",
              left: i() * 3,
              top: i() * 5,
              ...SLIP,
              borderRadius: 8,
              backgroundColor: "#ffffff",
              boxShadow: "0 0 0 0.5px rgba(28,27,34,0.18), 0 4px 14px rgba(28,27,34,0.12)",
            }}
          />
        )}
      </Each>
      <View style={{ ...SLIP, justifyContent: "center", paddingHorizontal: 13 }}>
        <Text style={{ numberOfLines: 1, fontSize: 14, lineHeight: 19, fontWeight: "600", color: INK }}>
          {props.receipts.length > 1 ? count(props.receipts.length) : (props.receipts[0]?.from ?? "")}
        </Text>
        <Text style={{ fontSize: 13, lineHeight: 18, fontVariant: ["tabular-nums"], color: MUTED }}>{money(sum(props.receipts))}</Text>
      </View>
    </View>
  );
}

/** Where the slips hang from the pointer: below a mouse, above a finger, so that what they are held over can be read. */
const hang = () => (windowSize().width >= 760 ? { x: 10, y: 14 } : { x: -SLIP.width / 2, y: -SLIP.height - 34 });

interface RowProps {
  receipt: Receipt;
  picked: boolean;
  /** What a drag that starts here takes along. */
  moving: Receipt[];
  onPick: () => void;
  refer: (row: { focus(): void }) => void;
}

function Row(props: RowProps) {
  return (
    <View
      dragValue={props.receipt.id}
      dragPreview={
        <View style={{ translate: [hang().x, hang().y] }}>
          <Slips receipts={props.moving} />
        </View>
      }
      class="data-dragging:opacity-40"
    >
      <Checkbox
        ref={props.refer}
        checked={props.picked}
        onChange={props.onPick}
        accessibilityLabel={`${props.receipt.from}, ${props.receipt.day}, ${money(props.receipt.cents)}`}
        class={`flex-row items-center px-4 ${props.picked ? "bg-[#efedfa]" : "hover:bg-[#f7f6f9]"} active:bg-[#e8e5f6] ${FOCUS}`}
        style={{ height: 60, gap: 14, borderBottomWidth: 1, borderColor: RULE, cursor: "pointer" }}
        indicatorClass="size-5 items-center justify-center rounded-md border-[1.5px] border-[#8b8794] checked:border-[#4338a8] checked:bg-[#4338a8]"
        indicator={<If when={props.picked}><CheckMark /></If>}
      >
        <View style={{ flex: 1 }}>
          <Text style={{ numberOfLines: 1, fontSize: 15, lineHeight: 21, fontWeight: "500", color: INK }}>{props.receipt.from}</Text>
          <Text style={{ fontSize: 13, lineHeight: 18, color: MUTED }}>{props.receipt.day}</Text>
        </View>
        <Text style={{ fontSize: 15, lineHeight: 21, fontVariant: ["tabular-nums"], color: INK }}>{money(props.receipt.cents)}</Text>
      </Checkbox>
    </View>
  );
}

interface TrayProps {
  category: Category;
  /** Its number on the keyboard, where there is one. */
  digit?: number;
  filed: Receipt[];
  open: boolean;
  /** What would move here by a press. */
  picked: Receipt[];
  moving: (id: string) => Receipt[];
  onPress: () => void;
  onFile: (receipts: Receipt[]) => void;
  compact: boolean;
}

function Tray(props: TrayProps) {
  /** What is held over it. */
  const held = signal<Receipt[]>([]);
  /** What was just let go here, and where. */
  const landing = signal<{ receipts: Receipt[]; x: number; y: number } | null>(null);
  const fall = createAnimatedValue(1);
  const news = () => held().filter((r) => r.tray !== props.category.id);
  const total = () => sum(props.filed) + sum(news());

  const land = async (receipts: Receipt[], x: number, y: number) => {
    if (reduceMotion()) return;
    fall.set(0);
    landing.set({ receipts, x, y });
    const { finished } = await fall.timing(1, { duration: 200, easing: "easeOut" });
    if (finished) landing.set(null);
  };

  return (
    <View
      canDrop={(id) => props.moving(id as string).some((r) => r.tray !== props.category.id)}
      onDragEnter={({ value }) => held.set(props.moving(value as string))}
      onDragLeave={() => held.set([])}
      onDrop={({ value, x, y }) => {
        const receipts = props.moving(value as string);
        held.set([]);
        void land(receipts, x, y);
        props.onFile(receipts);
      }}
      style={{ flex: props.compact ? 1 : undefined, zIndex: landing() ? 1 : 0 }}
    >
      <Button
        onPress={props.onPress}
        accessibilityLabel={
          props.picked.length
            ? `Move ${count(props.picked.length)} to ${props.category.name}`
            : `${props.category.name}, ${count(props.filed.length)}, ${money(sum(props.filed))}`
        }
        class={`active:scale-98 transition duration-100 ${FOCUS}`}
        style={{
          height: props.compact ? 74 : 92,
          borderRadius: 14,
          paddingHorizontal: 16,
          justifyContent: "center",
          cursor: "pointer",
          backgroundColor: held().length || props.open ? props.category.wash : "#ffffff",
          boxShadow: held().length ? `0 0 0 2px ${props.category.tint}` : "0 0 0 1px #e1dfe6",
        }}
      >
        <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
          <View style={{ width: 10, height: 10, borderRadius: 3, backgroundColor: props.category.tint }} />
          <Text style={{ flex: 1, fontSize: 15, lineHeight: 21, fontWeight: "600", color: INK }}>{props.category.name}</Text>
          <If when={props.digit !== undefined}>
            <Text
              style={{
                width: 20,
                fontSize: 12,
                lineHeight: 20,
                textAlign: "center",
                borderRadius: 5,
                backgroundColor: "#f0eef3",
                color: MUTED,
              }}
            >
              {String(props.digit)}
            </Text>
          </If>
        </View>
        <Text
          style={{
            marginTop: props.compact ? 0 : 3,
            fontSize: props.compact ? 17 : 21,
            lineHeight: props.compact ? 23 : 28,
            fontWeight: "600",
            letterSpacing: -0.3,
            fontVariant: ["tabular-nums"],
            color: news().length ? props.category.tint : INK,
          }}
        >
          {money(total())}
        </Text>
        <If when={!props.compact}>
          <Text style={{ fontSize: 13, lineHeight: 18, color: MUTED }}>
            {news().length
              ? `${money(sum(news()))} more`
              : props.picked.length
                ? `Move ${count(props.picked.length)} here`
                : count(props.filed.length)}
          </Text>
        </If>
      </Button>
      <If when={landing() !== null}>
        <View
          accessibilityElementsHidden
          style={{
            position: "absolute",
            left: 0,
            top: 0,
            pointerEvents: "none",
            transformOrigin: "0% 0%",
            translate: [
              fall.interpolate({ inputRange: [0, 1], outputRange: [(landing()?.x ?? 0) + hang().x, 10] }),
              fall.interpolate({ inputRange: [0, 1], outputRange: [(landing()?.y ?? 0) + hang().y, 34] }),
            ],
            scale: fall.interpolate({ inputRange: [0, 1], outputRange: [1, 0.3] }),
            opacity: fall.interpolate({ inputRange: [0, 0.5, 1], outputRange: [1, 1, 0] }),
          }}
        >
          <Slips receipts={landing()?.receipts ?? []} />
        </View>
      </If>
    </View>
  );
}

function TextButton(props: { label: string; onPress: () => void }) {
  return (
    <Button
      onPress={props.onPress}
      class={`h-9 justify-center rounded-lg px-3 hover:bg-[#efedfa] active:bg-[#e2dff4] ${FOCUS}`}
      style={{ cursor: "pointer" }}
    >
      <Text style={{ fontSize: 14, lineHeight: 20, fontWeight: "600", color: ACCENT }}>{props.label}</Text>
    </Button>
  );
}

// The page: a small studio's receipts of the month, waiting for a category.

const CATEGORIES: Category[] = [
  { id: "travel", name: "Travel", tint: "#1f5f9e", wash: "#e9f1f9" },
  { id: "materials", name: "Materials", tint: "#8a5a10", wash: "#f8f0e1" },
  { id: "software", name: "Software", tint: "#4338a8", wash: "#efedfa" },
  { id: "meals", name: "Meals", tint: "#97304f", wash: "#f9ebf0" },
];

const RECEIPTS: Receipt[] = (
  [
    ["Train tickets", "2 Dec", 8640, null],
    ["Paper merchant, four reams and a box of card", "2 Dec", 21475, null],
    ["Corner café", "3 Dec", 4280, null],
    ["Floor plan app, yearly", "4 Dec", 14400, null],
    ["Taxi, station", "4 Dec", 1950, null],
    ["Timber yard", "5 Dec", 38620, null],
    ["Coffee, site visit", "8 Dec", 1125, null],
    ["Two fonts", "9 Dec", 5900, null],
    ["Hotel, one night", "10 Dec", 23800, null],
    ["Hardware shop", "11 Dec", 6735, null],
    ["Noodles for five", "11 Dec", 3690, null],
    ["Cloud backup", "12 Dec", 1200, null],
    ["Train tickets", "20 Nov", 7420, "travel"],
    ["Timber yard", "24 Nov", 19950, "materials"],
    ["Glass cutter", "26 Nov", 12380, "materials"],
    ["Cloud backup", "12 Nov", 1200, "software"],
  ] as [string, string, number, string | null][]
).map(([from, day, cents, tray], i) => ({ id: `r${i}`, from, day, cents, tray }));

function App() {
  setColorScheme("light");
  const receipts = signal(RECEIPTS);
  /** The category whose receipts are listed; null: those that wait. */
  const view = signal<string | null>(null);
  const picked = signal<string[]>([]);
  const last = signal<{ text: string; before: Receipt[]; at: string | null } | null>(null);
  const rows: Record<string, { focus(): void } | undefined> = {};

  const listed = computed(() => receipts().filter((r) => r.tray === view()));
  const chosen = computed(() => listed().filter((r) => picked().includes(r.id)));
  const nameOf = (tray: string | null) => CATEGORIES.find((c) => c.id === tray)?.name ?? "Receipts to sort";
  const wide = () => windowSize().width >= 760;

  /** A drag takes the whole selection when it starts on it. */
  const moving = (id: string) => (picked().includes(id) ? chosen() : receipts().filter((r) => r.id === id));

  const settle = () => {
    if (reduceMotion()) return;
    LayoutAnimation.configureNext({
      duration: 180,
      create: { type: "easeOut", property: "opacity" },
      update: { type: "bezier", bezier: [0.2, 0.7, 0.2, 1] },
      // They went with the pointer: nothing of them stays behind.
      delete: { type: "linear", property: "opacity", duration: 1 },
    });
  };

  const file = (moved: Receipt[], tray: string | null, animated = true) => {
    const ids = moved.filter((r) => r.tray !== tray).map((r) => r.id);
    if (!ids.length) return;
    const text = tray ? `${count(ids.length)} filed under ${nameOf(tray)}` : `${count(ids.length)} back to sort`;
    last.set({ text, before: receipts(), at: view() });
    if (animated) settle();
    receipts.set(receipts().map((r) => (ids.includes(r.id) ? { ...r, tray } : r)));
    picked.set(picked().filter((id) => !ids.includes(id)));
    announce(text);
  };
  const undo = (animated = true) => {
    const step = last();
    if (!step) return;
    if (animated) settle();
    receipts.set(step.before);
    view.set(step.at);
    last.set(null);
    announce("Undone");
  };
  const show = (tray: string | null) => {
    view.set(tray);
    picked.set([]);
  };
  const pick = (id: string) => picked.set(picked().includes(id) ? picked().filter((p) => p !== id) : [...picked(), id]);
  const pickAll = () => picked.set(chosen().length === listed().length ? [] : listed().map((r) => r.id));

  // The keyboard: arrows go through the rows, a category's number files.
  let at = 0;
  const focusRow = (index: number) => {
    at = Math.max(0, Math.min(index, listed().length - 1));
    rows[listed()[at]?.id ?? ""]?.focus();
  };
  const onKey = (e: { key: string; metaKey?: boolean; ctrlKey?: boolean }) => {
    const command = e.metaKey || e.ctrlKey;
    const category = CATEGORIES[Number(e.key) - 1];
    if (command && e.key.toLowerCase() === "z") undo(false);
    else if (command) return;
    else if (e.key === "ArrowDown") focusRow(at + 1);
    else if (e.key === "ArrowUp") focusRow(at - 1);
    else if (e.key === "Escape") picked.set([]);
    else if (category) {
      const moved = chosen().length ? chosen() : listed().slice(at, at + 1);
      const next = listed().findIndex((r) => moved.includes(r));
      file(moved, category.id, false);
      setTimeout(() => focusRow(next), 0);
    }
  };

  const trays = (compact: boolean) => (
    <Each of={compact ? [0, 2] : [0, 1, 2, 3]}>
      {(first: () => number) => (
        <View style={{ flexDirection: "row", gap: 10 }}>
          <Each of={compact ? [first(), first() + 1] : [first()]}>
            {(i: () => number) => {
              const category = CATEGORIES[i()];
              return (
                <View style={{ flex: 1 }}>
                  <Tray
                    category={category}
                    digit={compact ? undefined : i() + 1}
                    compact={compact}
                    filed={receipts().filter((r) => r.tray === category.id)}
                    open={view() === category.id}
                    picked={category.id === view() ? [] : chosen()}
                    moving={moving}
                    onFile={(moved) => file(moved, category.id)}
                    onPress={() =>
                      chosen().length && view() !== category.id
                        ? file(chosen(), category.id)
                        : show(view() === category.id ? null : category.id)
                    }
                  />
                </View>
              );
            }}
          </Each>
        </View>
      )}
    </Each>
  );

  return (
    <View onKeyDown={onKey} style={{ flex: 1, alignItems: "center", backgroundColor: "#f6f5f8" }}>
      <View
        style={{
          flex: 1,
          width: Math.min(windowSize().width, 960),
          padding: wide() ? 32 : 0,
          paddingBottom: wide() ? 32 : 12,
          flexDirection: wide() ? "row" : "column",
          gap: wide() ? 24 : 12,
        }}
      >
        <View
          style={{ flex: 1, backgroundColor: "#ffffff", borderRadius: wide() ? 16 : 0, overflow: "hidden", boxShadow: "0 0 0 1px #e1dfe6" }}
        >
          <View
            style={{
              flexDirection: "row",
              alignItems: "center",
              gap: 14,
              paddingHorizontal: 16,
              paddingTop: 16,
              paddingBottom: 14,
              borderBottomWidth: 1,
              borderColor: RULE,
            }}
          >
            <Checkbox
              checked={listed().length > 0 && chosen().length === listed().length}
              indeterminate={chosen().length > 0 && chosen().length < listed().length}
              disabled={listed().length === 0}
              onChange={pickAll}
              accessibilityLabel="Select all"
              hitSlop={12}
              class={`rounded-md disabled:opacity-40 ${FOCUS}`}
              indicatorClass="size-5 items-center justify-center rounded-md border-[1.5px] border-[#8b8794] checked:border-[#4338a8] checked:bg-[#4338a8] indeterminate:border-[#4338a8] indeterminate:bg-[#4338a8]"
              indicator={
                <>
                  <If when={chosen().length > 0 && chosen().length === listed().length}>
                    <CheckMark />
                  </If>
                  <If when={chosen().length > 0 && chosen().length < listed().length}>
                    <View style={{ width: 9, height: 2, borderRadius: 1, backgroundColor: "#ffffff" }} />
                  </If>
                </>
              }
            />
            <View style={{ flex: 1 }}>
              <Text role="header" style={{ fontSize: 20, lineHeight: 27, fontWeight: "700", letterSpacing: -0.3, color: INK }}>
                {nameOf(view())}
              </Text>
              <Text style={{ fontSize: 14, lineHeight: 20, fontVariant: ["tabular-nums"], color: MUTED }}>
                {chosen().length
                  ? `${chosen().length} of ${listed().length} selected, ${money(sum(chosen()))}`
                  : `${count(listed().length)}, ${money(sum(listed()))}`}
              </Text>
            </View>
            <If when={view() !== null}>
              <If when={chosen().length > 0}><TextButton label="Take out" onPress={() => file(chosen(), null)} /></If>
              <TextButton label="Done" onPress={() => show(null)} />
            </If>
          </View>
          <Scroll style={{ flex: 1 }}>
            <Each of={listed()} key={(r: Receipt) => r.id}>
              {(receipt: () => Receipt) => (
                <Row
                  receipt={receipt()}
                  picked={picked().includes(receipt().id)}
                  moving={moving(receipt().id)}
                  onPick={() => {
                    at = listed().findIndex((r) => r.id === receipt().id);
                    pick(receipt().id);
                  }}
                  refer={(row) => (rows[receipt().id] = row)}
                />
              )}
            </Each>
            <If when={listed().length === 0}>
              <View style={{ alignItems: "center", paddingTop: 72, paddingHorizontal: 24, gap: 4 }}>
                <Text style={{ fontSize: 17, lineHeight: 24, fontWeight: "600", color: INK }}>
                  {view() ? "Nothing here yet" : "Everything is sorted"}
                </Text>
                <Text style={{ fontSize: 15, lineHeight: 22, textAlign: "center", color: MUTED }}>
                  {view() ? "Receipts you file here will be listed." : `${count(receipts().length)}, ${money(sum(receipts()))} in all`}
                </Text>
              </View>
            </If>
          </Scroll>
          <View
            style={{
              height: 48,
              flexDirection: "row",
              alignItems: "center",
              justifyContent: "space-between",
              paddingLeft: 16,
              paddingRight: 8,
              borderTopWidth: 1,
              borderColor: RULE,
            }}
          >
            <Text style={{ flex: 1, numberOfLines: 1, fontSize: 14, lineHeight: 20, color: MUTED }}>
              {chosen().length
                ? `Press a category to move ${chosen().length === 1 ? "it" : "them"}`
                : (last()?.text ?? (wide() ? "Drag to a category, or press its number" : "Hold and drag to a category"))}
            </Text>
            <If when={last() !== null}><TextButton label="Undo" onPress={() => undo()} /></If>
          </View>
        </View>
        <View style={{ width: wide() ? 264 : undefined, paddingHorizontal: wide() ? 0 : 12, gap: 10 }}>{trays(!wide())}</View>
      </View>
    </View>
  );
}

mount(App);
