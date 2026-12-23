// Recreated from Overdue invoices sheet that sends reminders by Divan Raj: https://kitesmotion.com/a/overdue-invoices-sheet-that-sends-reminders-466336
import {
  announce,
  cleanup,
  computed,
  createMotion,
  Image,
  LayoutAnimation,
  mount,
  safeArea,
  Scroll,
  setColorScheme,
  signal,
  Text,
  View,
  type JSX,
  type TextStyle,
  type ViewStyle,
} from "nsh";
import { Button, Sheet } from "nsh/base";

// A finance overview with a notice about overdue invoices. Review opens a sheet with
// the invoices; one press reminds every client, and the notice says so, then makes
// room. Undo in the activity below brings it back. `createReminders` holds what
// happens and knows nothing of the screen; the components only show it.

// ---------------------------------------------------------------------------------
// Data

interface Invoice {
  id: string;
  number: string;
  client: string;
  /** The client's mark: an SVG in a 40 by 40 box. */
  mark: string;
  amount: number;
  daysLate: number;
}

interface Activity {
  id: string;
  who: string;
  initials: string;
  color: string;
  what: string;
  when: string;
  tag?: "Approved" | "Sent" | "Paid";
}

const svg = (body: string, box = 40) =>
  `data:image/svg+xml,${encodeURIComponent(`<svg xmlns="http://www.w3.org/2000/svg" width="${box}" height="${box}" viewBox="0 0 ${box} ${box}">${body}</svg>`)}`;

const MARKS = {
  fjord: svg(
    `<defs><linearGradient id="s" x1="0" y1="0" x2="0" y2="1"><stop stop-color="#5f93dc"/><stop offset=".62" stop-color="#b5d2f3"/></linearGradient></defs>
    <rect width="40" height="40" fill="url(#s)"/><circle cx="28" cy="12" r="4.2" fill="#fff"/>
    <path d="M-2 28 9 16l7 7 5-5 11 10 10-3v17H-2z" fill="#e8f1fb"/><path d="M-2 28 9 16l3 9-5 6zM21 18l4 9 7 1z" fill="#fff"/>
    <path d="M-2 33c7-3 12 1 20-1s14-3 24 0v10H-2z" fill="#3f74c4"/>`,
  ),
  tessel: svg(
    `<rect width="40" height="40" fill="#1b2026"/><g fill="none" stroke="#e9e4d8" stroke-width="2.2"><path d="M11 29V11h18"/><path d="M16.5 29V16.5H29"/><path d="M22 29v-7h7"/></g><circle cx="27.8" cy="27.8" r="1.9" fill="#f0a35a"/>`,
  ),
  juniper: svg(
    `<rect width="40" height="40" fill="#f4d3ad"/><path d="M20 34V13" stroke="#2f4a3a" stroke-width="1.8" stroke-linecap="round"/>
    <g fill="#3f6b50"><path d="M20 28c-7 0-10-4-10-9 6 0 10 3 10 9z"/><path d="M20 28c7 0 10-4 10-9-6 0-10 3-10 9z"/><path d="M20 18c-4-1-6-5-5-10 4 2 6 5 5 10z"/><path d="M20 18c4-1 6-5 5-10-4 2-6 5-5 10z"/></g><circle cx="13" cy="28.5" r="2.3" fill="#c8553d"/><circle cx="27.5" cy="28.5" r="2.3" fill="#c8553d"/>`,
  ),
};

const INVOICES: Invoice[] = [
  { id: "a", number: "#1042", client: "Fjord Health", mark: MARKS.fjord, amount: 2140, daysLate: 12 },
  { id: "b", number: "#1047", client: "Tessel Labs", mark: MARKS.tessel, amount: 1872, daysLate: 8 },
  { id: "c", number: "#1051", client: "Juniper & Co", mark: MARKS.juniper, amount: 800, daysLate: 3 },
];

const ACTIVITY: Activity[] = [
  { id: "1", who: "Ayla K.", initials: "AK", color: "#c94f1e", what: "approved Brand Refresh billing", when: "2m ago", tag: "Approved" },
  { id: "2", who: "Jonas M.", initials: "JM", color: "#17181a", what: "sent the Q3 revenue summary", when: "18m ago", tag: "Sent" },
  { id: "3", who: "Priya S.", initials: "PS", color: "#5a62d6", what: "added Tessel Labs to retainers", when: "1h ago" },
  { id: "4", who: "Harbor Studio", initials: "HS", color: "#167f47", what: "paid invoice #1039", when: "3h ago", tag: "Paid" },
  { id: "5", who: "Jonas M.", initials: "JM", color: "#17181a", what: "updated the payment terms", when: "Yesterday" },
];

const REVENUE = [21, 23, 22, 25, 27, 26, 25.5, 28, 32, 33.5, 31, 25, 23.5, 24.5, 31, 36.5, 38, 38, 39.5, 40.5, 40, 38.5, 33, 31.5, 33, 39, 42.5, 41, 40.5, 44, 49, 50, 56];

/** Asks the server to remind these invoices' clients; resolves with the ids it could not. */
type SendReminders = (invoices: Invoice[]) => Promise<string[]>;

const sendReminders: SendReminders = () => new Promise((done) => setTimeout(() => done([]), 70));

const money = (n: number) => `$${String(Math.round(n)).replace(/\B(?=(\d{3})+$)/g, ",")}`;
const count = (n: number, one: string) => `${n} ${one}${n === 1 ? "" : "s"}`;
const days = (n: number) => count(n, "day");

// ---------------------------------------------------------------------------------
// State

/** The reminders of a set of invoices: which went out, which did not. */
function createReminders(invoices: () => Invoice[], send: SendReminders) {
  const sent = signal<string[]>([]);
  const failed = signal<string[]>([]);
  const sending = signal(false);
  /** It takes long enough to say so; a quick answer shows no "Sending…". */
  const slow = signal(false);
  let patience: ReturnType<typeof setTimeout> | undefined;
  const rest = () => {
    clearTimeout(patience);
    sending.set(false);
    slow.set(false);
  };
  cleanup(() => clearTimeout(patience));
  // Raised by undo, so that an answer still on its way is dropped.
  let round = 0;
  const waiting = computed(() => invoices().filter((i) => !sent().includes(i.id)));

  return {
    waiting,
    failed,
    sending,
    slow,
    isSent: (id: string) => sent().includes(id),
    /** Every client was reminded. */
    done: computed(() => invoices().length > 0 && waiting().length === 0),
    async send() {
      if (sending() || waiting().length === 0) return;
      const mine = round;
      const batch = waiting();
      sending.set(true);
      patience = setTimeout(() => slow.set(true), 250);
      const missed = await send(batch).catch(() => batch.map((i) => i.id));
      if (mine !== round) return;
      failed.set(missed);
      sent.set([...sent(), ...batch.filter((i) => !missed.includes(i.id)).map((i) => i.id)]);
      rest();
    },
    undo() {
      round += 1;
      sent.set([]);
      failed.set([]);
      rest();
    },
  };
}
type Reminders = ReturnType<typeof createReminders>;

/** Timers that end with the component. */
function createTimers() {
  let timers: ReturnType<typeof setTimeout>[] = [];
  const clear = () => {
    timers.forEach(clearTimeout);
    timers = [];
  };
  cleanup(clear);
  return { after: (ms: number, run: () => void) => void timers.push(setTimeout(run, ms)), clear };
}

// ---------------------------------------------------------------------------------
// Look

const INK = "#111213";
const GRAY = "#6b6d72";
const FAINT = "#707277";
const LINE = "#ededee";
const RUST = "#c2410c";
const GREEN = "#167f47";
const PAGE = "#f7f7f7";
/** The widest the phone layout grows. */
const COLUMN = 480;

const FOCUS: ViewStyle = { outlineWidth: 2, outlineColor: "#3b82f6", outlineOffset: 2 };
const FADE: ViewStyle = { transitionProperty: "colors, opacity, transform", transitionDuration: 200, transitionTimingFunction: "ease-out" };

const stroke = (d: string, width = 2) =>
  svg(`<path d="${d}" fill="none" stroke="#000" stroke-width="${width}" stroke-linecap="round" stroke-linejoin="round"/>`, 24);
const ICONS = {
  plus: stroke("M12 5v14M5 12h14"),
  send: stroke("M8 7h9v9M17 7 6 18", 2.4),
  download: stroke("M12 3v12M7.5 10.5 12 15l4.5-4.5M4 15v3a3 3 0 0 0 3 3h10a3 3 0 0 0 3-3v-3"),
  check: stroke("m5.5 12.5 4.5 4.5 9-10", 3.2),
  close: stroke("M7 7l10 10M17 7 7 17", 2.4),
  retry: stroke("M4 11a8 8 0 0 1 14-4.5L20 9M20 4v5h-5M20 13a8 8 0 0 1-14 4.5L4 15M4 20v-5h5"),
  wallet: svg(`<path fill-rule="evenodd" d="M6.5 4H16a2.5 2.5 0 0 1 2.5 2.5V8H19a2 2 0 0 1 2 2v.5h-4.5a3.5 3.5 0 0 0 0 7H21V18a2.5 2.5 0 0 1-2.5 2.5h-12A3.5 3.5 0 0 1 3 17V7.5A3.5 3.5 0 0 1 6.5 4zM7 7.2a.9.9 0 0 0 0 1.8h6a.9.9 0 0 0 0-1.8z"/><path fill-rule="evenodd" d="M16.5 12H21v4h-4.5a2 2 0 0 1 0-4zm.3 1.1a.9.9 0 1 0 0 1.8.9.9 0 0 0 0-1.8z"/>`, 24),
  bell: svg(`<path d="M12 3a6 6 0 0 0-6 6v3.2c0 .7-.2 1.3-.6 1.9l-1 1.6A1.2 1.2 0 0 0 5.4 17.5h13.2a1.2 1.2 0 0 0 1-1.8l-1-1.6c-.4-.6-.6-1.2-.6-1.9V9a6 6 0 0 0-6-6zM9.5 19h5a2.5 2.5 0 0 1-5 0z"/>`, 24),
  flag: svg(`<path d="M5 3.5a1 1 0 0 1 2 0V4c2.5-1 4.8-.6 6.8.2 1.7.7 3 .9 4.7.4.8-.2 1.5.3 1.5 1.1v7.2c0 .5-.3.9-.8 1.1-2.3.8-4.2.5-6.2-.3-1.9-.8-3.7-1-6-.1V21a1 1 0 0 1-2 0z"/>`, 24),
  more: svg(`<path d="M8.5 6.3v11.4c0 .8.9 1.2 1.5.7l7-5.7c.5-.4.5-1.1 0-1.5l-7-5.6c-.6-.5-1.5-.1-1.5.7z"/>`, 24),
};

function Icon(props: { name: keyof typeof ICONS; size: number; color: string }) {
  return <Image src={ICONS[props.name]} fadeDuration={0} style={{ width: props.size, height: props.size, tintColor: props.color }} />;
}

/** One of two contents in the same place. The old one is nearly gone before the new
 * one shows, so the two never read as doubled text. */
function Swap(props: { on: boolean; from: JSX.Element; to: JSX.Element; rise?: number }) {
  const rise = props.rise ?? 0;
  const layer = (shown: boolean, from: number): ViewStyle => ({
    opacity: shown ? 1 : 0,
    translate: [0, shown ? 0 : from],
    transitionProperty: "opacity, transform",
    transitionDuration: shown ? 180 : 100,
    transitionDelay: shown ? 70 : 0,
    transitionTimingFunction: "ease-out",
  });
  return (
    <View>
      <View accessibilityElementsHidden={props.on} style={layer(!props.on, -rise)}>
        {props.from}
      </View>
      <View accessibilityElementsHidden={!props.on} style={{ position: "absolute", top: 0, left: 0, right: 0, bottom: 0, ...layer(props.on, rise) }}>
        {props.to}
      </View>
    </View>
  );
}

/** The green check that pops onto the corner of what was done. */
function DoneBadge(props: { shown: boolean; delay?: number; size: number }) {
  return (
    <View
      style={{
        position: "absolute",
        right: -4,
        bottom: -4,
        width: props.size,
        height: props.size,
        borderRadius: props.size / 2,
        borderWidth: 2,
        borderColor: "#ffffff",
        backgroundColor: GREEN,
        alignItems: "center",
        justifyContent: "center",
        opacity: props.shown ? 1 : 0,
        scale: props.shown ? 1 : 0.4,
        transitionProperty: "opacity, transform",
        transitionDuration: 220,
        transitionDelay: props.shown ? (props.delay ?? 0) : 0,
        transitionTimingFunction: "cubic-bezier(0.3, 1.4, 0.5, 1)",
      }}
    >
      <Icon name="check" size={props.size * 0.55} color="#ffffff" />
    </View>
  );
}

function Mark(props: { src: string; size: number; ring?: boolean }) {
  return (
    <Image
      src={props.src}
      fadeDuration={0}
      style={{
        width: props.size,
        height: props.size,
        borderRadius: props.size / 2,
        ...(props.ring ? { borderWidth: 2, borderColor: "#ffffff" } : {}),
      }}
    />
  );
}

const CARD: ViewStyle = { backgroundColor: "#ffffff", borderRadius: 22 };
const TITLE: TextStyle = { fontSize: 15, lineHeight: 20, fontWeight: "600", letterSpacing: -0.15, color: INK };
const NOTE: TextStyle = { fontSize: 13, lineHeight: 18, color: GRAY };

// ---------------------------------------------------------------------------------
// The sheet

function InvoiceRow(props: { invoice: Invoice; index: number; count: number; reminders: Reminders }) {
  // The sheet comes first, then its rows one after another.
  const enter = createMotion({ enter: RISE, delay: 80 + Math.min(props.index, 4) * 40 });
  const sent = () => props.reminders.isSent(props.invoice.id);
  const failed = () => props.reminders.failed().includes(props.invoice.id);
  return (
    <View
      accessible
      accessibilityLabel={`${props.invoice.client}, invoice ${props.invoice.number}, ${money(props.invoice.amount)}, ${days(props.invoice.daysLate)} late${sent() ? ", reminder sent" : failed() ? ", reminder not sent" : ""}`}
      style={{ height: 64, flexDirection: "row", alignItems: "center", gap: 12, borderBottomWidth: props.index === props.count - 1 ? 0 : 1, borderColor: LINE, ...enter.style }}
    >
      <View>
        <Mark src={props.invoice.mark} size={38} />
        <DoneBadge shown={sent()} delay={80 + props.index * Math.min(140, 420 / Math.max(1, props.count - 1))} size={20} />
      </View>
      <View style={{ flex: 1, gap: 1 }}>
        <Text style={{ numberOfLines: 1, ...TITLE, fontWeight: "500" }}>
          {props.invoice.client}
        </Text>
        <Text style={{ numberOfLines: 1, ...NOTE, color: FAINT }}>
          {props.invoice.number} · <Text style={{ color: RUST }}>{failed() ? "Not sent, try again" : `${days(props.invoice.daysLate)} late`}</Text>
        </Text>
      </View>
      <Text style={{ fontSize: 15.5, fontWeight: "600", letterSpacing: -0.2, color: INK, fontVariant: ["tabular-nums"] }}>{money(props.invoice.amount)}</Text>
    </View>
  );
}

const RISE = {
  duration: 260,
  keyframes: {
    opacity: [0, 1],
    translateY: [{ value: 26, easing: [0.1, 0.8, 0.2, 1] as [number, number, number, number] }, 0],
  },
};

function OverdueSheet(props: { open: boolean; invoices: Invoice[]; reminders: Reminders; onOpenChange: (open: boolean) => void; onClosed: () => void }) {
  return (
    <Sheet
      open={props.open}
      onOpenChange={(e) => props.onOpenChange(e.open)}
      onClose={() => props.onClosed()}
      closeOnSwipe
      accessibilityLabel="Overdue invoices"
      backdropStyle={{ backgroundColor: "rgba(0,0,0,0.29)" }}
      popupStyle={{ alignItems: "center", paddingHorizontal: 8, paddingBottom: safeArea().bottom + 8, maxHeight: "92%" }}
    >
      <SheetCard {...props} />
    </Sheet>
  );
}

function SheetCard(props: { invoices: Invoice[]; reminders: Reminders; onOpenChange: (open: boolean) => void }) {
  const r = props.reminders;
  // Rides a little behind the sheet, so it settles instead of stopping.
  const card = createMotion({
    enter: { duration: 460, keyframes: { scale: [0.98, 1], translateY: [{ value: 90, easing: [0.16, 0.84, 0.24, 1] }, 0] } },
  });
  const action = createMotion({ enter: RISE, delay: 80 + Math.min(props.invoices.length, 5) * 40 });
  const total = () => props.invoices.reduce((sum, i) => sum + i.amount, 0);
  const label = () => {
    if (r.slow()) return "Sending…";
    // All sent, the label fades out as it was.
    const n = count(r.waiting().length || props.invoices.length, "reminder");
    return r.failed().length > 0 ? `Resend ${n}` : `Send ${n}`;
  };
  return (
    <View
      style={{
        width: "100%",
        maxWidth: COLUMN,
        flexShrink: 1,
        borderRadius: 30,
        backgroundColor: "#ffffff",
        paddingHorizontal: 20,
        paddingBottom: 22,
        boxShadow: "0 -6px 30px rgba(0,0,0,0.10)",
        ...card.style,
      }}
    >
      <View style={{ width: 36, height: 4, borderRadius: 2, marginTop: 10, alignSelf: "center", backgroundColor: "#d9d9db" }} />
      <View style={{ flexDirection: "row", alignItems: "center", marginTop: 16, marginBottom: 12 }}>
        <View style={{ flex: 1 }}>
          <Text role="header" style={{ fontSize: 20, lineHeight: 27, fontWeight: "600", letterSpacing: -0.4, color: INK }}>
            Overdue invoices
          </Text>
          <Text style={{ ...NOTE, fontSize: 14, lineHeight: 21, color: GRAY }}>
            <Text style={{ color: RUST, fontWeight: "500" }}>{money(total())}</Text> across {count(props.invoices.length, "client")}
          </Text>
        </View>
        <Button
          accessibilityLabel="Close"
          hitSlop={8}
          onPress={() => props.onOpenChange(false)}
          style={{ width: 30, height: 30, borderRadius: 15, alignItems: "center", justifyContent: "center", backgroundColor: "#f4f4f5", ...FADE }}
          hoverStyle={{ backgroundColor: "#ebebed" }}
          activeStyle={{ scale: 0.97 }}
          focusVisibleStyle={FOCUS}
        >
          <Icon name="close" size={16} color="#3c3e42" />
        </Button>
      </View>

      <Scroll style={{ flexShrink: 1 }} scrollbar={props.invoices.length > 5}>
        <Each of={props.invoices} key={(i: Invoice) => i.id}>
          {(i, index) => <InvoiceRow invoice={i()} index={index()} count={props.invoices.length} reminders={r} />}
        </Each>
      </Scroll>

      <View style={{ marginTop: 14, ...action.style }}>
        <Button
          onPress={() => void r.send()}
          busy={r.sending()}
          accessibilityLabel={r.done() ? "Reminders sent" : label()}
          style={{ height: 52, borderRadius: 26, justifyContent: "center", backgroundColor: r.done() ? GREEN : INK, ...FADE }}
          activeStyle={{ scale: 0.97 }}
          focusVisibleStyle={FOCUS}
        >
          <Swap
            on={r.done()}
            from={<Text style={{ ...ACTION, opacity: r.slow() ? 0.75 : 1 }}>{label()}</Text>}
            to={
              <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "center", gap: 9 }}>
                <Icon name="check" size={16} color="#ffffff" />
                <Text style={ACTION}>Reminders sent</Text>
              </View>
            }
          />
        </Button>
      </View>
      <Text style={{ marginTop: 16, textAlign: "center", fontSize: 12, lineHeight: 16, color: r.failed().length > 0 ? RUST : FAINT }}>
        {r.failed().length > 0
          ? `${count(r.failed().length, "reminder")} did not go out.`
          : props.invoices.length === 1
            ? "Your client gets a friendly email with a payment link."
            : "Each client gets a friendly email with a payment link."}
      </Text>
    </View>
  );
}

const ACTION: TextStyle = { textAlign: "center", fontSize: 16, lineHeight: 22, fontWeight: "500", color: "#ffffff" };

// ---------------------------------------------------------------------------------
// The overview

function RevenueCard() {
  const stats = [
    { name: "Invoiced", value: "$112.4k", color: INK },
    { name: "Collected", value: "$86.4k", color: GREEN },
    { name: "Outstanding", value: "$26.0k", color: "#ea580c" },
  ];
  return (
    <View style={{ ...CARD, padding: 16, paddingBottom: 14 }}>
      <View style={{ flexDirection: "row", justifyContent: "space-between" }}>
        <View style={{ paddingTop: 4 }}>
          <Text style={{ ...NOTE, fontSize: 13.5 }}>Net revenue · November</Text>
          <Text style={{ marginTop: 6, fontSize: 34, lineHeight: 42, fontWeight: "600", letterSpacing: -1.3, color: INK }}>
            $86,420<Text style={{ color: "#8b8d92" }}>.18</Text>
          </Text>
        </View>
        <View style={{ alignItems: "flex-end", gap: 8 }}>
          <Image accessibilityLabel="Revenue rose through November" src={SPARK} fadeDuration={0} style={{ width: 104, height: 40, marginRight: -2 }} />
          <View style={{ height: 22, borderRadius: 11, borderWidth: 1, borderColor: "#c9ecd8", backgroundColor: "#effaf4", paddingHorizontal: 8, justifyContent: "center" }}>
            <Text style={{ fontSize: 11.5, fontWeight: "500", color: GREEN }}>+12.4% vs Oct</Text>
          </View>
        </View>
      </View>
      <View style={{ height: 1, marginTop: 14, marginBottom: 16, backgroundColor: "#f1f1f2" }} />
      <View style={{ flexDirection: "row" }}>
        {stats.map((s, i) => (
          <View style={{ flex: 1, gap: 3, paddingLeft: i === 0 ? 0 : 14, borderLeftWidth: i === 0 ? 0 : 1, borderColor: "#f1f1f2" }}>
            <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
              <View style={{ width: 6, height: 6, borderRadius: 3, backgroundColor: s.color }} />
              <Text style={{ fontSize: 12.5, lineHeight: 17, color: GRAY }}>{s.name}</Text>
            </View>
            <Text style={{ fontSize: 17, lineHeight: 23, fontWeight: "600", letterSpacing: -0.4, color: INK }}>{s.value}</Text>
          </View>
        ))}
      </View>
    </View>
  );
}

const SPARK = (() => {
  const w = 104, h = 40, pad = 5;
  const lo = Math.min(...REVENUE), hi = Math.max(...REVENUE);
  const at = (i: number) => [1.5 + (i / (REVENUE.length - 1)) * (w - 1.5 - pad), h - 3 - ((REVENUE[i] - lo) / (hi - lo)) * (h - 3 - pad)];
  // Through the middles of the segments, so the line has no corners.
  let d = `M${at(0)}`;
  for (let i = 1; i < REVENUE.length - 1; i++) {
    const [x, y] = at(i), [nx, ny] = at(i + 1);
    d += `Q${x} ${y} ${(x + nx) / 2} ${(y + ny) / 2}`;
  }
  const [x, y] = at(REVENUE.length - 1);
  d += `L${x} ${y}`;
  return `data:image/svg+xml,${encodeURIComponent(`<svg xmlns="http://www.w3.org/2000/svg" width="${w}" height="${h}" viewBox="0 0 ${w} ${h}"><defs><linearGradient id="g" x1="0" y1="0" x2="0" y2="1"><stop stop-color="#ea580c" stop-opacity=".22"/><stop offset="1" stop-color="#ea580c" stop-opacity="0"/></linearGradient></defs><path d="${d}V${h}H1.5z" fill="url(#g)"/><path d="${d}" fill="none" stroke="#ea580c" stroke-width="1.7" stroke-linejoin="round" stroke-linecap="round"/><circle cx="${x}" cy="${y}" r="3" fill="#fff" stroke="#ea580c" stroke-width="1.7"/></svg>`)}`;
})();

function QuickAction(props: { icon: keyof typeof ICONS; label: string }) {
  return (
    <Button accessibilityLabel={props.label} class="group" style={{ flex: 1, alignItems: "center", gap: 7, borderRadius: 16 }} focusVisibleStyle={FOCUS}>
      <View class="transition duration-200 group-active:scale-95" style={{ width: 57, height: 57, borderRadius: 19, backgroundColor: "#ffffff", alignItems: "center", justifyContent: "center" }}>
        <Icon name={props.icon} size={21} color={INK} />
      </View>
      <Text style={{ numberOfLines: 1, fontSize: 12, lineHeight: 17, color: "#3c3e42" }}>
        {props.label}
      </Text>
    </Button>
  );
}

function OverdueBanner(props: { invoices: Invoice[]; sent: boolean; onReview: () => void }) {
  const total = () => props.invoices.reduce((sum, i) => sum + i.amount, 0);
  const oldest = () => Math.max(...props.invoices.map((i) => i.daysLate));
  return (
    <View style={{ ...CARD, padding: 16, paddingBottom: 15, gap: 12 }}>
      <View style={{ flexDirection: "row", alignItems: "center", gap: 12 }}>
        <View>
          <View
            style={{ width: 40, height: 40, borderRadius: 12, borderWidth: 1, alignItems: "center", justifyContent: "center", borderColor: props.sent ? "#c9ecd8" : "#e4e4e6", backgroundColor: props.sent ? "#e9f8f0" : "#ffffff", ...FADE }}
          >
            <Icon name="flag" size={20} color="#6b6d71" />
          </View>
          <DoneBadge shown={props.sent} size={17} />
        </View>
        <View style={{ flex: 1, gap: 2 }}>
          <Text style={TITLE}>{count(props.invoices.length, "invoice")} overdue</Text>
          <Swap
            on={props.sent}
            rise={5}
            from={
              <Text style={{ ...NOTE, numberOfLines: 1 }}>
                <Text style={{ color: RUST, fontWeight: "500" }}>{money(total())}</Text> outstanding · oldest {days(oldest())}
              </Text>
            }
            to={
              <Text style={{ ...NOTE, numberOfLines: 1 }}>
                <Text style={{ color: GREEN, fontWeight: "500" }}>Reminders sent</Text> · just now
              </Text>
            }
          />
        </View>
      </View>
      <View style={{ flexDirection: "row", alignItems: "center" }}>
        {props.invoices.slice(0, 3).map((i, n) => (
          <View style={{ marginLeft: n === 0 ? -2 : -9 }}>
            <Mark src={i.mark} size={31} ring />
          </View>
        ))}
        <Text style={{ ...NOTE, flex: 1, marginLeft: 8 }}>{count(props.invoices.length, "client")}</Text>
        <Button
          onPress={() => props.onReview()}
          disabled={props.sent}
          hasPopup
          hitSlop={8}
          accessibilityLabel={props.sent ? "Reminders sent" : "Review overdue invoices"}
          style={{ width: 73, height: 33, borderRadius: 17, justifyContent: "center", backgroundColor: props.sent ? GREEN : INK, ...FADE }}
          activeStyle={{ scale: 0.97 }}
          focusVisibleStyle={FOCUS}
        >
          <Swap on={props.sent} from={<Text style={PILL}>Review</Text>} to={<Text style={PILL}>Sent</Text>} />
        </Button>
      </View>
    </View>
  );
}

const PILL: TextStyle = { textAlign: "center", fontSize: 13.5, lineHeight: 18, fontWeight: "500", color: "#ffffff" };

const TAGS = {
  Approved: { color: GREEN, border: "#c9ecd8", fill: "#effaf4" },
  Paid: { color: GREEN, border: "#c9ecd8", fill: "#effaf4" },
  Sent: { color: "#5a4fcf", border: "#dcd8f8", fill: "#f4f2ff" },
};

function ActivityRow(props: { item: Activity; first: boolean; onUndo?: () => void }) {
  return (
    <View style={{ flexDirection: "row", alignItems: "center", gap: 12, paddingVertical: 13, marginHorizontal: 16, borderTopWidth: props.first ? 0 : 1, borderColor: "#f1f1f2" }}>
      <View style={{ width: 38, height: 38, borderRadius: 19, alignItems: "center", justifyContent: "center", backgroundColor: props.item.color }}>
        <Text style={{ fontSize: 13, fontWeight: "600", letterSpacing: 0.2, color: "#ffffff" }}>{props.item.initials}</Text>
      </View>
      <View style={{ flex: 1, gap: 1 }}>
        <Text style={{ fontSize: 14, lineHeight: 19, color: "#3c3e42" }}>
          <Text style={{ fontWeight: "600", color: INK }}>{props.item.who}</Text> {props.item.what}
        </Text>
        <Text style={{ fontSize: 12, lineHeight: 17, color: FAINT }}>{props.item.when}</Text>
      </View>
      <If when={props.onUndo}>
        <Button
          onPress={() => props.onUndo?.()}
          accessibilityLabel="Undo the reminders"
          hitSlop={8}
          style={{ height: 30, paddingHorizontal: 13, borderRadius: 15, justifyContent: "center", backgroundColor: "#f1f1f2", ...FADE }}
          hoverStyle={{ backgroundColor: "#e8e8ea" }}
          activeStyle={{ scale: 0.97 }}
          focusVisibleStyle={FOCUS}
        >
          <Text style={{ fontSize: 13, fontWeight: "500", color: INK }}>Undo</Text>
        </Button>
      </If>
      <If when={props.item.tag}>
        {(tag) => (
          <View style={{ height: 22, borderRadius: 11, borderWidth: 1, paddingHorizontal: 8, justifyContent: "center", borderColor: TAGS[tag()].border, backgroundColor: TAGS[tag()].fill }}>
            <Text style={{ fontSize: 11.5, fontWeight: "500", color: TAGS[tag()].color }}>{tag()}</Text>
          </View>
        )}
      </If>
    </View>
  );
}

function RoundButton(props: { icon: keyof typeof ICONS; label: string; dot?: boolean; onPress?: () => void }) {
  return (
    <Button
      accessibilityLabel={props.label}
      hitSlop={4}
      onPress={() => props.onPress?.()}
      style={{ width: 40, height: 40, borderRadius: 20, backgroundColor: "#ffffff", alignItems: "center", justifyContent: "center", ...FADE }}
      activeStyle={{ scale: 0.97 }}
      focusVisibleStyle={FOCUS}
    >
      <Icon name={props.icon} size={20} color="#55575b" />
      <View style={{ position: "absolute", right: 11, top: 9, width: 7, height: 7, borderRadius: 4, borderWidth: 1, borderColor: "#ffffff", backgroundColor: "#ea580c", ...FADE, opacity: props.dot ? 1 : 0 }} />
    </Button>
  );
}

function Overview(props: { invoices: Invoice[]; send: SendReminders }) {
  const reminders = createReminders(() => props.invoices, props.send);
  const open = signal(false);
  const allActivity = signal(false);
  /** The notice: there, saying the reminders went out, or gone. */
  const notice = signal<"due" | "sent" | "gone">("due");
  const reminded = signal(false);
  const steps = createTimers();
  const banner = createMotion();

  const send: Reminders = {
    ...reminders,
    async send() {
      await reminders.send();
      if (!reminders.done()) {
        if (reminders.failed().length > 0) announce(`${count(reminders.failed().length, "reminder")} did not go out`);
        return;
      }
      announce("Reminders sent");
      // Long enough to see each client ticked off.
      steps.after(950, () => open.set(false));
    },
  };

  // Once the sheet is gone the notice takes over: it says so, then makes room.
  const settle = () => {
    if (!reminders.done() || notice() !== "due") return;
    steps.clear();
    steps.after(60, () => notice.set("sent"));
    steps.after(900, () => {
      void banner.play({ duration: 200, easing: "easeOut", keyframes: { opacity: [1, 0], scale: [1, 0.95] } });
      steps.after(90, () => {
        LayoutAnimation.configureNext({ duration: 340, update: { type: "spring", springDamping: 1 }, create: { type: "easeOut", property: "opacity" } });
        reminded.set(true);
        notice.set("gone");
      });
    });
  };

  const undo = () => {
    steps.clear();
    reminders.undo();
    announce("Reminders taken back");
    LayoutAnimation.configureNext({ duration: 340, update: { type: "spring", springDamping: 1 }, delete: { type: "easeOut", property: "opacity", duration: 120 } });
    reminded.set(false);
    notice.set("due");
    void banner.play({ delay: 130, duration: 300, easing: "easeOut", keyframes: { opacity: [0, 1], scale: [0.95, 1] } });
  };

  const activity = () => {
    const rows = allActivity() ? ACTIVITY : ACTIVITY.slice(0, 3);
    if (!reminded()) return rows;
    const you: Activity = { id: "you", who: "You", initials: "ME", color: GREEN, what: `reminded ${count(props.invoices.length, "client")}`, when: "Just now" };
    return [you, ...rows];
  };

  return (
    <View style={{ flex: 1, backgroundColor: PAGE }}>
      <Scroll style={{ flex: 1 }} scrollbar={false} contentStyle={{ alignItems: "center", pointerEvents: open() ? "none" : "auto", paddingTop: safeArea().top + 24, paddingBottom: safeArea().bottom + 28 }}>
        <View style={{ width: "100%", maxWidth: COLUMN, paddingHorizontal: 16 }}>
          <View style={{ flexDirection: "row", alignItems: "center", gap: 8, marginBottom: 14 }}>
            <View style={{ flex: 1 }}>
              <Text role="header" style={{ fontSize: 28, lineHeight: 34, fontWeight: "600", letterSpacing: -0.7, color: INK }}>
                Overview
              </Text>
              <Text style={{ ...NOTE, fontSize: 14, lineHeight: 20 }}>Monday, Nov 2</Text>
            </View>
            <RoundButton icon="bell" label={notice() === "due" && props.invoices.length > 0 ? "Notifications, 1 new" : "Notifications"} dot={notice() === "due" && props.invoices.length > 0} onPress={() => props.invoices.length > 0 && notice() === "due" && open.set(true)} />
            <RoundButton icon="plus" label="New" />
          </View>

          <RevenueCard />

          <View style={{ flexDirection: "row", marginTop: 14, marginBottom: 14, marginHorizontal: -2 }}>
            <QuickAction icon="plus" label="New invoice" />
            <QuickAction icon="send" label="Send report" />
            <QuickAction icon="wallet" label="Request" />
            <QuickAction icon="download" label="Export" />
          </View>

          <If when={props.invoices.length > 0}>
            {/* Gone, the notice takes no room but fades where it is. */}
            <View style={{ height: notice() === "gone" ? 0 : undefined, pointerEvents: notice() === "gone" ? "none" : "auto" }} accessibilityElementsHidden={notice() === "gone"}>
              <View style={{ paddingBottom: 18, ...banner.style }}>
                <OverdueBanner invoices={props.invoices} sent={notice() !== "due"} onReview={() => open.set(true)} />
              </View>
            </View>
          </If>

          <View style={{ flexDirection: "row", alignItems: "center", marginBottom: 12 }}>
            <Text role="header" style={{ flex: 1, fontSize: 18, lineHeight: 24, fontWeight: "600", letterSpacing: -0.3, color: INK }}>
              Team activity
            </Text>
            <Button
              onPress={() => {
                LayoutAnimation.configureNext({ duration: 260, update: { type: "easeOut" }, create: { type: "easeOut", property: "opacity" }, delete: { type: "easeOut", property: "opacity", duration: 120 } });
                allActivity.set(!allActivity());
              }}
              expanded={allActivity()}
              hitSlop={6}
              style={{ height: 32, paddingLeft: 14, paddingRight: 9, borderRadius: 16, flexDirection: "row", alignItems: "center", gap: 2, backgroundColor: "#ffffff", boxShadow: "0 2px 8px rgba(0,0,0,0.05)", ...FADE }}
              activeStyle={{ scale: 0.97 }}
              focusVisibleStyle={FOCUS}
            >
              <Text style={{ fontSize: 13.5, fontWeight: "500", color: INK }}>{allActivity() ? "Show less" : "View all"}</Text>
              <Icon name="more" size={13} color={INK} />
            </Button>
          </View>
          <View style={{ ...CARD, overflow: "hidden" }}>
            <Each of={activity()} key={(a: Activity) => a.id}>
              {(a, index) => <ActivityRow item={a()} first={index() === 0} onUndo={a().id === "you" ? undo : undefined} />}
            </Each>
          </View>
        </View>
      </Scroll>

      <OverdueSheet open={open()} invoices={props.invoices} reminders={send} onOpenChange={open.set} onClosed={settle} />
    </View>
  );
}

setColorScheme("light");
mount(() => <Overview invoices={INVOICES} send={sendReminders} />);
