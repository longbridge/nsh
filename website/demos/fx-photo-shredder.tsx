// Inspired by Photo Shredder by Gabriel Obholz: https://memorabl.es/work/photo-shredder
//
// Old papers that need not be kept any longer. Tick some and shred them, or
// push the page itself into the slot and let go. It can be stopped by hand
// while it runs, pulled out again, and put back for ten seconds after.
//
// One number moves everything: `feed`, how far the page has come down. Above
// the slot the page is whole, below it the shader hangs it in strips, so
// running the number backwards closes every cut.
//
// What to take: `Papers` takes the papers as a prop. STRIPS cuts whatever is
// its child, so `Page` can be any view.
import {
  cleanup,
  colorScheme,
  createAnimatedValue,
  Easing,
  type GestureResponderEvent,
  mount,
  type PanEvent,
  reduceMotion,
  Scroll,
  ShaderEffect,
  signal,
  Text,
  untracked,
  View,
  windowSize,
} from "nsh";
import { Button, Checkbox } from "nsh/base";

type Paper = {
  id: string;
  name: string;
  note: string;
  size: string;
  /** Has to be kept until this year. */
  until?: number;
  from: string;
  body: string;
  rows: [string, string][];
};

const PAPERS: Paper[] = [
  { id: "lease", name: "Rental agreement, flat 14", note: "Ended in 2018", size: "1.2 MB", from: "Lettings office", body: "This agreement is made between the owner of flat 14 on the second floor and the tenant named below. It starts on the date given and can be ended by either side with three months' notice in writing.", rows: [["Tenant", "I. Varga"], ["From", "1 May 2014"], ["To", "30 April 2018"], ["Rent", "€740 a month"]] },
  { id: "pay", name: "Payslip, March 2017", note: "Kept for 8 years", size: "84 KB", from: "Joinery, pay office", body: "Pay for the month of March 2017. Please check the figures and tell the office within two weeks if anything is not right. This slip replaces the one sent on 24 March.", rows: [["Employee", "I. Varga"], ["Hours", "152"], ["Before tax", "€2,460.00"], ["Paid out", "€1,874.20"]] },
  { id: "tax", name: "Tax return 2025", note: "Keep until 2032", until: 2032, size: "640 KB", from: "Revenue Office, District 3", body: "We have received your return for the year 2025. Keep this copy and the receipts that belong to it for seven years. We may ask to see them during that time.", rows: [["Name", "I. Varga"], ["Year", "2025"], ["Received", "9 April 2026"], ["Refund", "€312.00"]] },
  { id: "clinic", name: "Clinic letter, 2016", note: "Copy, the clinic has the original", size: "210 KB", from: "Hand clinic", body: "Thank you for coming in on 11 October. The wrist has healed well and no further visits are planned. You can go back to your usual work. Please call us if the pain returns.", rows: [["Patient", "I. Varga"], ["Seen on", "11 October 2016"], ["By", "Dr. Osei"], ["Next visit", "None"]] },
  { id: "router", name: "Router guarantee", note: "Ran out in 2017", size: "96 KB", from: "Router maker", body: "This guarantee covers faults in material and make for two years from the day of purchase. Keep it together with the receipt. It does not cover damage by water or lightning.", rows: [["Model", "PW 20"], ["Serial", "0417 3385"], ["Bought", "6 June 2015"], ["Ends", "6 June 2017"]] },
  { id: "card", name: "Library card form", note: "Moved away in 2018", size: "52 KB", from: "Public library", body: "Please fill in this form and hand it in at the desk with something that shows your address. Your card will be ready in a week. Books can be kept for four weeks.", rows: [["Name", "I. Varga"], ["Address", "Flat 14"], ["Card", "20 771"], ["Issued", "2 June 2014"]] },
];

const LIGHT = {
  page: "#eceff2",
  card: "#ffffff",
  ink: "#20262d",
  soft: "#5f6872",
  line: "#e6e9ed",
  hover: "#f4f6f8",
  chosen: "#eaf0f6",
  quiet: "#eef1f4",
  strong: "#20262d",
  onStrong: "#ffffff",
  mark: "#2f5f8a",
  danger: "#a8362a",
  bar: "#30373f",
  lip: "#59636e",
};
const DARK: typeof LIGHT = {
  page: "#14171a",
  card: "#1e2226",
  ink: "#e9ecef",
  soft: "#9aa3ad",
  line: "#2d3238",
  hover: "#24292e",
  chosen: "#27313b",
  quiet: "#2b3137",
  strong: "#e9ecef",
  onStrong: "#1a1e22",
  mark: "#8fbce4",
  danger: "#c4493b",
  bar: "#050607",
  lip: "#48515a",
};
const FOCUS = "focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-[#2f5f8a] dark:focus-visible:outline-[#8fbce4]";

/** The page and what is under it, before scaling. */
const W = 300;
const H = 392;
const SIDE = 34;
const TOP = 16;
/** From the page's foot to the slot. */
const GAP = 30;
const SLOT = TOP + H + GAP;
const BAR = 12;
/** How long the strips hang before they are out of sight. */
const BIN = 132;
/** Everything has passed. */
const END = GAP + H + BAR + BIN;
/** Points a second. */
const PACE = 470;
const TEN = 10000;

const STRIPS = /* wgsl */ `
struct Uniforms { k: f32, feed: f32, limit: f32, veil: f32, pile: f32, night: f32, bar: vec3f, lip: vec3f }

const SIZE = vec2f(${W}.0, ${H}.0);
const LEFT = ${SIDE}.0;
const TOP = ${TOP}.0;
const SLOT = ${SLOT}.0;
const BAR = ${BAR}.0;
const BIN = ${BIN}.0;
const STRIP = 12.5;

fn hash(n: f32) -> f32 { return fract(sin(n * 91.345 + 4.7) * 4758.5453); }
fn box(p: vec2f, center: vec2f, half: vec2f, r: f32) -> f32 {
  let q = abs(p - center) - half + vec2f(r);
  return length(max(q, vec2f(0.0))) + min(max(q.x, q.y), 0.0) - r;
}
fn ink(p: vec2f) -> vec3f {
  return sample_content((p + vec2f(LEFT, TOP)) * uniforms.k / nsh.size).rgb;
}
fn over(under: vec4f, color: vec3f, a: f32) -> vec4f {
  return vec4f(mix(under.rgb, color, a), a + under.a * (1.0 - a));
}

fn shade(uv: vec2f) -> vec4f {
  let q = uv * nsh.size / uniforms.k;
  let px = 1.0 / (uniforms.k * nsh.scale);
  let paper = 1.0 - 0.1 * uniforms.night;
  // Past the limit the hand pulls against the rollers.
  let feed = uniforms.feed / uniforms.k;
  let down = clamp(feed, 0.0, uniforms.limit) + 0.16 * max(feed - uniforms.limit, 0.0) + 0.06 * min(feed, 0.0);
  let p = q - vec2f(LEFT, TOP + down);
  var c = vec4f(0.0);

  if (q.y < SLOT) {
    // The shadow, then the sheets behind, then the page.
    let shadow = box(p, SIZE * 0.5 + vec2f(0.0, 5.0), SIZE * 0.5, 3.0);
    c = over(c, vec3f(0.08, 0.1, 0.13), (0.13 + 0.25 * uniforms.night) * smoothstep(13.0, -9.0, shadow));
    for (var n = 2.0; n > 0.0; n -= 1.0) {
      let d = box(p, SIZE * 0.5 + vec2f(5.0, -5.0) * n, SIZE * 0.5, 2.0);
      let there = clamp(uniforms.pile - n, 0.0, 1.0);
      c = over(c, vec3f(0.955 - 0.035 * n) * paper, there * smoothstep(px, -px, d));
      c = over(c, vec3f(0.5, 0.54, 0.58), there * 0.35 * smoothstep(1.4 * px, 0.0, abs(d)));
    }
    let d = box(p, SIZE * 0.5, SIZE * 0.5, 2.0);
    c = over(c, ink(p) * paper, smoothstep(px, -px, d));
    let near = smoothstep(SLOT - 16.0, SLOT, q.y) * smoothstep(1.0, 0.0, d);
    c = vec4f(c.rgb * (1.0 - 0.22 * near), c.a);
  } else {
    let hang = (q.y - SLOT - BAR) / BIN;
    if (hang > 0.0 && hang < 1.0 && p.y < SIZE.y + 1.0 && p.y > -1.0) {
      let at = floor(p.x / STRIP);
      var top = -1.0;
      for (var j = -2.0; j <= 2.0; j += 1.0) {
        let i = at + j;
        if (i < 0.0 || i >= 24.0) { continue; }
        let r = hash(i);
        // Each strip leans its own way and turns a little as it runs.
        let lean = (r - 0.5) * 17.0 * hang * hang + sin(hang * 3.0 + r * 40.0 + down * 0.012) * 2.2 * hang;
        let turned = 1.0 - (0.08 + 0.3 * hash(i + 60.0)) * hang;
        let x = (p.x - (i + 0.5) * STRIP - lean) / turned;
        let edge = abs(x) - STRIP * 0.5;
        let z = hash(i + 30.0);
        let cover = smoothstep(px, -px, edge) * smoothstep(SIZE.y, SIZE.y - px, p.y) * smoothstep(0.0, px, p.y);
        if (cover > 0.0 && z > top) {
          let light = 1.0 - hang * (0.05 + 0.17 * hash(i + 90.0)) - 0.12 * hang * smoothstep(-2.2, 0.0, edge);
          let place = vec2f((i + 0.5) * STRIP + x, clamp(p.y, 1.0, SIZE.y - 1.0));
          let a = max(cover, c.a);
          c = vec4f(mix(c.rgb, ink(place) * light * paper, cover), a);
          if (cover > 0.99) { top = z; }
        }
      }
      let under = 1.0 - 0.3 * smoothstep(0.09, 0.0, hang);
      c = vec4f(c.rgb * under, c.a * smoothstep(1.0, 0.45, hang));
    }
  }
  c.a *= uniforms.veil;

  // The slot.
  let bar = box(q, vec2f(LEFT + SIZE.x * 0.5, SLOT + BAR * 0.5), vec2f(SIZE.x * 0.5 + 18.0, BAR * 0.5), BAR * 0.5);
  let tone = mix(uniforms.lip, uniforms.bar, smoothstep(0.0, 3.5, q.y - SLOT));
  c = over(c, tone, smoothstep(px, -px, bar));
  return vec4f(c.rgb, c.a);
}`;

/** The page as the shader reads it: ordinary text on white. */
function Page(props: { paper: Paper; k: number }) {
  const k = () => props.k;
  return (
    <View
      style={{
        position: "absolute",
        left: SIDE * k(),
        top: TOP * k(),
        width: W * k(),
        height: H * k(),
        padding: 28 * k(),
        backgroundColor: "#ffffff",
      }}
    >
      <Text style={{ fontSize: 10.5 * k(), lineHeight: 15 * k(), color: "#5f6872" }}>{props.paper.from}</Text>
      <Text style={{ marginTop: 14 * k(), fontSize: 18 * k(), lineHeight: 24 * k(), fontWeight: 600, color: "#20262d" }}>
        {props.paper.name}
      </Text>
      <Text style={{ marginTop: 12 * k(), fontSize: 11.5 * k(), lineHeight: 18 * k(), color: "#2d343c" }}>{props.paper.body}</Text>
      <View style={{ marginTop: 14 * k() }}>
        {[0, 1, 2, 3].map((i) => (
          <View style={{ height: 25 * k(), flexDirection: "row", alignItems: "center", borderTopWidth: 1, borderTopColor: "#dfe3e8" }}>
            <Text style={{ width: 84 * k(), fontSize: 11 * k(), lineHeight: 15 * k(), color: "#5f6872" }}>{props.paper.rows[i][0]}</Text>
            <Text style={{ fontSize: 11 * k(), lineHeight: 15 * k(), color: "#20262d" }}>{props.paper.rows[i][1]}</Text>
          </View>
        ))}
      </View>
    </View>
  );
}

const files = (n: number) => (n === 1 ? "1 file" : `${n} files`);
const rgb = (hex: string): [number, number, number] =>
  [1, 3, 5].map((i) => parseInt(hex.slice(i, i + 2), 16) / 255) as [number, number, number];

/** The list, the page and the slot it goes through. */
function Papers(props: { papers: Paper[] }) {
  const { papers } = props;
  const paper = (id: string) => papers.find((p) => p.id === id)!;
  const c = () => (colorScheme() === "dark" ? DARK : LIGHT);
  const wide = () => windowSize().width >= 860;
  const k = () => (wide() ? 1 : 0.66);
  const row = () => (wide() ? 58 : 50);
  const listWidth = () => (wide() ? 420 : Math.min(420, windowSize().width - 24));

  /** The papers still there, the ones ticked, and the ones that can be put back. */
  const kept = signal(papers.map((p) => p.id));
  const ticked = signal<string[]>([]);
  const shredded = signal<string[] | undefined>(undefined);
  const shown = signal<string | undefined>(papers[0].id);
  const stage = signal<"rest" | "ask" | "feeding" | "through">("rest");
  const refused = signal<string | undefined>(undefined);

  /** In the window's points, so that it keeps to the finger at any size. */
  const feed = createAnimatedValue(0);
  const veil = createAnimatedValue(1);
  const limit = signal(GAP);
  /** Counts what happens to the page, so that what was waiting knows it is out of date. */
  let turn = 0;
  let clock: ReturnType<typeof setTimeout> | undefined;
  cleanup(() => clearTimeout(clock));
  let asked = 0;
  /** Of the shredded papers, the ones to tick again when they come back. */
  let wereTicked: string[] = [];

  /** What goes in together: the ticked papers when the page is one of them. */
  const together = () => shredded() ?? (shown() && ticked().includes(shown()!) ? ticked() : shown() ? [shown()!] : []);

  const appear = () => {
    veil.set(0);
    veil.timing(1, { duration: reduceMotion() ? 0 : 160 });
  };
  /** Shows a paper; one that was running is through at once. */
  const look = (id: string | undefined) => {
    refused.set(undefined);
    if (untracked(stage) === "ask") stage.set("rest");
    if (id === untracked(shown) && untracked(stage) !== "through" && untracked(stage) !== "feeding") return;
    turn++;
    if (untracked(stage) === "feeding") expire();
    stage.set("rest");
    limit.set(GAP);
    feed.set(0);
    shown.set(id);
    appear();
  };
  /** Ten seconds to think again. */
  const expire = () => {
    clearTimeout(clock);
    clock = setTimeout(() => {
      shredded.set(undefined);
      if (stage() === "through") look(kept()[0]);
    }, TEN);
  };

  const run = async (from: number) => {
    const mine = ++turn;
    stage.set("feeding");
    limit.set(END);
    feed.set(from * k());
    if (reduceMotion()) {
      await veil.timing(0, { duration: 160 });
      feed.set(END * k());
    } else await feed.timing(END * k(), { duration: ((END - from) / PACE) * 1000, easing: Easing.linear });
    if (mine !== turn) return;
    veil.set(1);
    stage.set("through");
    expire();
  };
  const shred = (from: number) => {
    const ids = together();
    clearTimeout(clock);
    wereTicked = ticked().filter((id) => ids.includes(id));
    shredded.set(ids);
    kept.set(kept().filter((id) => !ids.includes(id)));
    ticked.set(ticked().filter((id) => !ids.includes(id)));
    run(from);
  };
  const back = async () => {
    const ids = shredded();
    if (!ids) return;
    clearTimeout(clock);
    turn++;
    if (stage() === "rest" || stage() === "ask") {
      // Another page is lying there: this one comes back up in its place.
      shown.set(ids[0]);
      feed.set(END * k());
    }
    const { value } = await feed.stop();
    refused.set(undefined);
    stage.set("rest");
    limit.set(END);
    veil.set(1);
    kept.set(papers.map((p) => p.id).filter((id) => kept().includes(id) || ids.includes(id)));
    ticked.set([...ticked(), ...wereTicked]);
    shredded.set(undefined);
    if (reduceMotion()) {
      feed.set(0);
      appear();
    } else feed.timing(0, { duration: 180 + 380 * (value / (END * k())), easing: Easing.out(Easing.cubic) });
  };

  const tick = (id: string) => {
    const on = !ticked().includes(id);
    ticked.set(on ? [...ticked(), id] : ticked().filter((other) => other !== id));
    if (stage() === "ask") stage.set("rest");
    if (on) look(id);
  };
  const main = () => {
    if (ticked().length === 0 && shredded()) return void back();
    if (stage() !== "ask") {
      if (!ticked().includes(shown() ?? "")) look(ticked()[0]);
      asked = Date.now();
      stage.set("ask");
    } else if (Date.now() - asked > 350) shred(0); // Not by the second half of a double click.
  };

  // By hand. The page goes in only when it is let go at the slot.
  let grabbed = false;
  const press = async (_: GestureResponderEvent) => {
    grabbed = false;
    if (stage() !== "feeding") return;
    turn++;
    const { value } = await feed.stop();
    if (!grabbed) limit.set(Math.max(value / k(), GAP));
  };
  const grab = (e: PanEvent) => {
    grabbed = true;
    refused.set(undefined);
    if (stage() === "ask") stage.set("rest");
    limit.set(Math.max((e.value?.y ?? 0) / k(), GAP));
  };
  const drop = (e: PanEvent) => {
    const free = (e.value?.y ?? 0) / k();
    const at = Math.max(0, Math.min(free, limit())) + 0.16 * Math.max(free - limit(), 0);
    const running = stage() === "feeding";
    if (at >= GAP - 2 && e.velocity.y > -500) {
      const locked = together().map(paper).find((p) => p.until);
      if (!locked) return void (running ? run(at) : shred(at));
      refused.set(`${locked.name} has to be kept until ${locked.until}.`);
    }
    feed.set(at * k());
    if (running) back();
    else feed.spring(0, { stiffness: 320, damping: 34, velocity: e.velocity.y });
  };
  /** Held and let go without a drag: it runs on. */
  const release = async () => {
    if (grabbed || stage() !== "feeding") return;
    const { value } = await feed.stop();
    if (!grabbed && stage() === "feeding") run(value / k());
  };

  const message = () => {
    const n = shredded()?.length ?? 0;
    if (refused()) return refused()!;
    if (stage() === "ask") return `Shred ${files(ticked().length)}?`;
    if (ticked().length) return `${files(ticked().length)} ticked`;
    if (stage() === "feeding") return `Shredding ${files(n)}`;
    if (n) return `${n === 1 ? paper(shredded()![0]).name : files(n)} shredded, final in a few seconds`;
    return kept().length ? "Tick files, or push the page into the slot" : "";
  };
  const undoing = () => ticked().length === 0 && shredded() !== undefined;

  return (
    <Scroll
      style={{ flex: 1, backgroundColor: c().page }}
      contentStyle={{ flexGrow: 1, alignItems: "center", justifyContent: "center", paddingTop: 8, paddingBottom: 8 }}
    >
      <View
        onKeyDown={(e) => {
          if (e.key === "Escape" && stage() === "ask") stage.set("rest");
        }}
        style={{ flexDirection: wide() ? "row" : "column-reverse", alignItems: "center", gap: wide() ? 44 : 6 }}
      >
        <View style={{ width: listWidth(), borderRadius: 16, backgroundColor: c().card }}>
          <View style={{ height: wide() ? 58 : 48, justifyContent: "center", paddingLeft: 20, paddingRight: 20 }}>
            <Text role="header" style={{ fontSize: 16, lineHeight: 22, fontWeight: 600, color: c().ink }}>Papers past their time</Text>
          </View>
          <View style={{ height: row() * papers.length, overflow: "hidden" }}>
            {papers.map((p) => {
              const here = () => kept().includes(p.id);
              const on = () => ticked().includes(p.id);
              /** How many papers are above it. */
              const place = () => papers.slice(0, papers.indexOf(p)).filter((other) => kept().includes(other.id)).length;
              return (
                <View
                  style={{
                    position: "absolute",
                    left: 0,
                    right: 0,
                    top: 0,
                    height: row(),
                    translate: [0, row() * place()],
                    opacity: here() ? 1 : 0,
                    pointerEvents: here() ? "auto" : "none",
                    transitionProperty: "opacity, translate",
                    transitionDuration: reduceMotion() ? 0 : 220,
                    transitionTimingFunction: "cubic-bezier(0.22, 1, 0.36, 1)",
                  }}
                >
                  <If when={here()}>
                    <Button
                      accessibilityLabel={`Show ${p.name}`}
                      onPress={() => look(p.id)}
                      class={FOCUS}
                      hoverStyle={{ backgroundColor: shown() === p.id ? c().chosen : c().hover }}
                      style={{
                        position: "absolute",
                        left: 8,
                        right: 8,
                        top: 1,
                        bottom: 1,
                        borderRadius: 10,
                        flexDirection: "row",
                        alignItems: "center",
                        gap: 12,
                        paddingLeft: 48,
                        paddingRight: 12,
                        backgroundColor: shown() === p.id ? c().chosen : "transparent",
                      }}
                    >
                      <View style={{ flex: 1, minWidth: 0 }}>
                        <Text style={{ fontSize: 14.5, lineHeight: 20, fontWeight: 500, color: c().ink, numberOfLines: 1 }}>{p.name}</Text>
                        <Text style={{ fontSize: 12.5, lineHeight: 17, color: c().soft, numberOfLines: 1 }}>{p.note}</Text>
                      </View>
                      <Text style={{ fontSize: 12.5, lineHeight: 17, fontVariant: ["tabular-nums"], color: c().soft }}>{p.size}</Text>
                    </Button>
                    <Checkbox
                      accessibilityLabel={p.until ? `${p.name}, has to be kept until ${p.until}` : `Tick ${p.name}`}
                      checked={on()}
                      disabled={p.until !== undefined}
                      onChange={() => tick(p.id)}
                      hitSlop={12}
                      class={`rounded-md ${FOCUS}`}
                      style={{ position: "absolute", left: 22, top: row() / 2 - 10, width: 20, height: 20 }}
                      indicatorStyle={{
                        width: 20,
                        height: 20,
                        borderRadius: 6,
                        borderWidth: 1.5,
                        alignItems: "center",
                        justifyContent: "center",
                        borderColor: on() ? c().mark : c().soft,
                        backgroundColor: on() ? c().mark : "transparent",
                        opacity: p.until ? 0.35 : 1,
                      }}
                      indicator={
                        <View
                          style={{
                            width: 10,
                            height: 6,
                            marginTop: -3,
                            borderLeftWidth: 2,
                            borderBottomWidth: 2,
                            borderColor: c().card,
                            rotate: "-45deg",
                            opacity: on() ? 1 : 0,
                          }}
                        />
                      }
                    />
                  </If>
                </View>
              );
            })}
            <View
              style={{
                position: "absolute",
                left: 0,
                right: 0,
                top: 0,
                bottom: 0,
                alignItems: "center",
                justifyContent: "center",
                opacity: kept().length ? 0 : 1,
                pointerEvents: "none",
              }}
            >
              <Text style={{ fontSize: 14, lineHeight: 20, color: c().soft }}>Nothing left to shred</Text>
            </View>
          </View>
          <View
            style={{
              minHeight: wide() ? 72 : 64,
              flexDirection: "row",
              alignItems: "center",
              gap: 8,
              paddingLeft: 20,
              paddingRight: 14,
              borderTopWidth: 1,
              borderTopColor: c().line,
            }}
          >
            <Text
              accessibilityLiveRegion="polite"
              style={{ flex: 1, minWidth: 0, fontSize: 13.5, lineHeight: 19, color: refused() ? c().ink : c().soft, numberOfLines: 2 }}
            >
              {message()}
            </Text>
            <If when={stage() === "ask" || (ticked().length > 0 && shredded() !== undefined)}>
              <Button
                onPress={() => (stage() === "ask" ? stage.set("rest") : back())}
                class={FOCUS}
                activeStyle={{ scale: 0.97 }}
                style={{
                  height: 42,
                  justifyContent: "center",
                  paddingLeft: 14,
                  paddingRight: 14,
                  borderRadius: 11,
                  backgroundColor: c().quiet,
                }}
              >
                <Text style={{ fontSize: 14, lineHeight: 19, fontWeight: 600, color: c().ink }}>
                  {stage() === "ask" ? "Keep" : "Put back"}
                </Text>
              </Button>
            </If>
            <Button
              disabled={ticked().length === 0 && !undoing()}
              onPress={main}
              class={FOCUS}
              activeStyle={{ scale: 0.97 }}
              style={{
                height: 42,
                justifyContent: "center",
                paddingLeft: 18,
                paddingRight: 18,
                borderRadius: 11,
                backgroundColor: undoing() ? c().quiet : stage() === "ask" ? c().danger : ticked().length ? c().strong : c().quiet,
              }}
            >
              <Text
                style={{
                  fontSize: 14,
                  lineHeight: 19,
                  fontWeight: 600,
                  color: undoing() ? c().ink : stage() === "ask" ? "#ffffff" : ticked().length ? c().onStrong : c().soft,
                }}
              >
                {undoing() ? "Put back" : "Shred"}
              </Text>
            </Button>
          </View>
        </View>

        <View style={{ width: (W + SIDE * 2) * k(), height: (SLOT + BAR + BIN) * k() }}>
          <ShaderEffect
            source={STRIPS}
            paused
            uniforms={{
              k: k(),
              feed,
              limit: limit(),
              veil: shown() ? veil : 0,
              pile: together().length,
              night: colorScheme() === "dark" ? 1 : 0,
              bar: rgb(c().bar),
              lip: rgb(c().lip),
            }}
            accessibilityElementsHidden
            importantForAccessibility="no-hide-descendants"
            style={{ position: "absolute", left: 0, top: 0, right: 0, bottom: 0, pointerEvents: "none" }}
          >
            <Page paper={paper(shown() ?? papers[0].id)} k={k()} />
          </ShaderEffect>
          {/* What the hand holds: the part of the page above the slot. */}
          <If when={shown() !== undefined && stage() !== "through"}>
            <View
              style={{ position: "absolute", left: 0, right: 0, top: 0, height: SLOT * k(), overflow: "hidden", pointerEvents: "box-none" }}
            >
              <View
                testID="page"
                accessibilityLabel={shown() ? `${paper(shown()!).name}. ${paper(shown()!).body}` : ""}
                pan={{ y: feed }}
                onPanStart={grab}
                onPanEnd={drop}
                onTouchStart={press}
                onTouchEnd={release}
                style={{
                  position: "absolute",
                  left: SIDE * k(),
                  top: TOP * k(),
                  width: W * k(),
                  height: H * k(),
                  cursor: "grab",
                  translate: [0, feed],
                }}
              />
            </View>
          </If>
        </View>
      </View>
    </Scroll>
  );
}

mount(() => <Papers papers={PAPERS} />);
