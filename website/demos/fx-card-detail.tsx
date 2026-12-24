// Inspired by Job card that expands into the vacancy by prosku.a: https://kitesmotion.com/a/job-card-that-expands-into-the-vacancy-800892
//
// Walks for the weekend. A card is the first page of its walk: pressed, it grows to the whole screen with everything it
// shows staying in sight, the profile rises and the rest appears below. Dragging down takes the page along with the
// finger and lets it fall back into its place in the list.
//
// What to take: `createWalks` keeps what is saved and planned, `createOpening` which card is open and where it came
// from.
import {
  type AnimatedNode,
  type AnimatedValue,
  announce,
  cleanup,
  createAnimatedValue,
  Image,
  LayoutAnimation,
  mount,
  type PanEvent,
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
import { Button, Toggle } from "nsh/base";

/** Springs there, or is there at once for people who ask for less motion. */
function springTo(value: AnimatedValue, to: number, config: Parameters<AnimatedValue["spring"]>[1]) {
  if (reduceMotion()) value.set(to);
  else value.spring(to, config);
}

// ---------------------------------------------------------------------------------
// Data

interface Point {
  name: string;
  km: number;
  /** Metres above the sea. */
  height: number;
}
interface Walk {
  id: string;
  name: string;
  place: string;
  hours: string;
  tone: { fill: string; hill: string; ink: string };
  about: string;
  points: Point[];
  tips: string[];
}

const TONES = {
  moss: { fill: "#e1e8da", hill: "#6f8a62", ink: "#3f5535" },
  lake: { fill: "#dce7ed", hill: "#5b8098", ink: "#2c5167" },
  clay: { fill: "#f1e1d5", hill: "#b57a55", ink: "#7a4425" },
  heath: { fill: "#e9e0ea", hill: "#8d6f94", ink: "#5f4167" },
};

const points = (line: string): Point[] =>
  line.split(", ").map((p) => {
    const [name, km, height] = p.split("/");
    return { name, km: Number(km), height: Number(height) };
  });

const WALKS: Walk[] = [
  {
    id: "larch",
    name: "Larch Ridge loop",
    place: "Upper valley",
    hours: "4 h 30",
    tone: TONES.moss,
    about:
      "Up through the larches, then an hour along the open ridge with the lake below on both sides. The way down is gentle and mostly shaded.",
    points: points(
      "Mill car park/0/640, Footbridge/2.1/780, Alder hut/4.4/1120, Ridge cross/6.2/1390, Goat saddle/8.7/1210, Chapel/11.3/820, Mill car park/12.8/640",
    ),
    tips: ["Alder hut serves lunch until 3 pm", "Water at the footbridge and the chapel", "Dogs on a lead above the hut"],
  },
  {
    id: "shore",
    name: "North shore path",
    place: "Lake Senne",
    hours: "2 h 45",
    tone: TONES.lake,
    about: "A flat path along the water with three small beaches. Go in the morning, when the sun is on this side.",
    points: points("Boat house/0/412, Reed bay/2.6/418, Old quarry/4.9/466, Pebble beach/7.3/414, Ferry stop/9.5/412"),
    tips: ["The ferry back leaves every hour", "Good for prams as far as Reed bay"],
  },
  {
    id: "kiln",
    name: "Kiln hill and back",
    place: "South woods",
    hours: "1 h 50",
    tone: TONES.clay,
    about: "Short and steep to the ruined lime kilns, with a bench at the top that looks west. Lovely at the end of the day.",
    points: points("Forest gate/0/510, Spring/1.2/600, Kilns/2.7/790, Lookout/3.1/826, Forest gate/6/510"),
    tips: ["Take a light for the way down after 7 pm", "Slippery after rain"],
  },
  {
    id: "heath",
    name: "Heath and seven stones",
    place: "High moor",
    hours: "5 h 15",
    tone: TONES.heath,
    about: "A long, quiet round over the moor. The path is easy to follow, but there is no shelter, so look at the sky first.",
    points: points(
      "Moor inn/0/870, First stones/3.8/960, Black pool/7.2/1010, Seven stones/10.4/1085, Shepherd's wall/13.1/940, Moor inn/16.4/870",
    ),
    tips: ["No shelter and no water on the way", "The inn is closed on Mondays"],
  },
];

const climb = (walk: Walk) => walk.points.reduce((sum, p, i) => sum + Math.max(0, i ? p.height - walk.points[i - 1].height : 0), 0);
const length = (walk: Walk) => walk.points[walk.points.length - 1].km;

// ---------------------------------------------------------------------------------
// The profile, drawn from the points

const PROFILE = { width: 350, height: 100 };

/** Where a point is on the drawing, from 0 to 1 each way. */
const spot = (walk: Walk, p: Point) => {
  const heights = walk.points.map((q) => q.height);
  const low = Math.min(...heights);
  // A flat walk looks flat: the scale never shows less than 400 m.
  const range = Math.max(400, Math.max(...heights) - low);
  return { x: p.km / length(walk), y: 0.86 - ((p.height - low) / range) * 0.74 };
};

function drawProfile(walk: Walk) {
  const at = walk.points.map((p) => ({ x: spot(walk, p).x * PROFILE.width, y: spot(walk, p).y * PROFILE.height }));
  // Smooth, and level at every point, so no hill is higher than the walk really goes.
  const line = at
    .map((p, i) =>
      i === 0 ? `M${p.x} ${p.y}` : `C${(at[i - 1].x + p.x) / 2} ${at[i - 1].y} ${(at[i - 1].x + p.x) / 2} ${p.y} ${p.x} ${p.y}`,
    )
    .join("");
  const { width, height } = PROFILE;
  return `data:image/svg+xml,${encodeURIComponent(
    `<svg xmlns="http://www.w3.org/2000/svg" width="${width}" height="${height}" viewBox="0 0 ${width} ${height}" preserveAspectRatio="none"><path d="${line}V${height}H0z" fill="${walk.tone.hill}" fill-opacity="0.22"/><path d="${line}" fill="none" stroke="${walk.tone.hill}" stroke-width="2" vector-effect="non-scaling-stroke"/></svg>`,
  )}`;
}

// ---------------------------------------------------------------------------------
// State

function createWalks(walks: Walk[]) {
  const saved = signal<string[]>(["shore"]);
  const planned = signal<string | undefined>(undefined);
  return {
    walks,
    isSaved: (w: Walk) => saved().includes(w.id),
    save: (w: Walk) => saved.set(saved().includes(w.id) ? saved().filter((id) => id !== w.id) : [...saved(), w.id]),
    isPlanned: (w: Walk) => planned() === w.id,
    plan(w: Walk) {
      planned.set(planned() === w.id ? undefined : w.id);
      announce(planned() ? `${w.name} is planned for Saturday` : "No longer planned");
    },
  };
}
type Walks = ReturnType<typeof createWalks>;

interface Box {
  left: number;
  top: number;
  width: number;
  height: number;
}

/** Which walk is open, and the frame it grows from and falls back to. */
function createOpening() {
  const walk = signal<Walk | undefined>(undefined);
  const from = signal<Box>({ left: 0, top: 0, width: 0, height: 0 });
  const grown = signal(false);
  /** The page under the finger, or on its way back: how far down it is. */
  const pulled = createAnimatedValue(0);
  let card: ViewRef | undefined;
  let round = 0;
  cleanup(() => ++round);
  return {
    walk,
    from,
    grown,
    pulled,
    async open(w: Walk, frame: ViewRef, button: ViewRef) {
      const mine = ++round;
      const place = await frame.measure();
      if (!place || mine !== round) return;
      card = button;
      pulled.set(0);
      from.set({ left: place.pagePosition.x, top: place.pagePosition.y, width: place.bounds.size.width, height: place.bounds.size.height });
      grown.set(false);
      walk.set(w);
      // It first stands where the card is, then grows from there.
      setTimeout(() => {
        if (mine !== round) return;
        if (!reduceMotion()) LayoutAnimation.configureNext(GROW);
        grown.set(true);
      }, 0);
    },
    /** Pressed again on its way back, it turns round. */
    reopen() {
      if (!walk() || grown()) return;
      ++round;
      if (!reduceMotion()) LayoutAnimation.configureNext(GROW);
      grown.set(true);
    },
    close(velocity = 0) {
      if (!walk()) return;
      const mine = ++round;
      // The frame goes back to the card while what the finger pulled goes back to nothing:
      // together one movement, which starts with the speed of the hand.
      springTo(pulled, 0, { ...SPRING, velocity });
      const closed = () => {
        if (mine !== round) return;
        walk.set(undefined);
        card?.focus();
      };
      if (!reduceMotion()) LayoutAnimation.configureNext(GROW, closed);
      grown.set(false);
      if (reduceMotion()) setTimeout(closed, 0);
    },
  };
}
type Opening = ReturnType<typeof createOpening>;

// ---------------------------------------------------------------------------------
// Look

const INK = "#1f211c";
const PAGE = "#f6f5f1";
const COLUMN = 480;
const ROUND = 26;

/** Settles in about 320 ms and never passes its place. */
const SPRING = { stiffness: 330, damping: 36.5, mass: 1 };
const GROW = { duration: 320, update: { type: "spring", ...SPRING } } as const;

const FOCUS: ViewStyle = { outlineWidth: 2, outlineColor: INK, outlineOffset: 2 };
const QUICK: ViewStyle = {
  transitionProperty: "colors, opacity, transform",
  transitionDuration: 180,
  transitionTimingFunction: "ease-out",
};
const BODY: TextStyle = { fontSize: 15.5, lineHeight: 23, color: INK };
const NOTE: TextStyle = { fontSize: 13.5, lineHeight: 18, fontVariant: ["tabular-nums"] };

const glyph = (d: string, fill = "none") =>
  `data:image/svg+xml,${encodeURIComponent(`<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24"><path d="${d}" fill="${fill}" stroke="#000" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/></svg>`)}`;
const MARK = "M7 4.5h10a1 1 0 0 1 1 1V20l-6-4.3L6 20V5.5a1 1 0 0 1 1-1z";
const ICONS = {
  save: glyph(MARK),
  saved: glyph(MARK, "#000"),
  close: glyph("m6.5 6.5 11 11M17.5 6.5l-11 11"),
  check: glyph("m5.5 12.5 4.2 4.2 8.8-9.2"),
};

function Icon(props: { name: keyof typeof ICONS; size: number; color: string }) {
  return <Image src={ICONS[props.name]} fadeDuration={0} style={{ width: props.size, height: props.size, tintColor: props.color }} />;
}

// ---------------------------------------------------------------------------------
// The top of a walk: the whole card, and the head of the page

function WalkHead(props: { walk: Walk; walks: Walks; page: boolean; grown: boolean; live: boolean }) {
  const { walk, walks } = props;
  const { tone } = walk;
  const figures = [`${length(walk)} km`, `${climb(walk)} m up`, walk.hours];
  return (
    // Only the save button takes presses here; the rest go to the card or the page behind.
    <View style={{ pointerEvents: "box-none", flexShrink: 0, paddingTop: props.grown ? safeArea().top + 26 : 18, paddingBottom: 18 }}>
      <View style={{ pointerEvents: "box-none", flexDirection: "row", alignItems: "flex-start", paddingLeft: 20, paddingRight: 12 }}>
        <View style={{ pointerEvents: "none", flex: 1, gap: 3 }}>
          <Text style={{ ...NOTE, color: tone.ink, numberOfLines: 1 }}>{walks.isPlanned(walk) ? "Planned for Saturday" : walk.place}</Text>
          <Text
            role={props.page ? "header" : undefined}
            style={{ fontSize: 21, lineHeight: 27, fontWeight: "600", letterSpacing: -0.5, color: INK, numberOfLines: 1 }}
          >
            {walk.name}
          </Text>
        </View>
        <Toggle
          accessibilityLabel={`Save ${walk.name}`}
          pressed={walks.isSaved(walk)}
          onChange={() => walks.save(walk)}
          disabled={!props.live}
          style={{ width: 44, height: 44, marginTop: -4, borderRadius: 22, alignItems: "center", justifyContent: "center", ...QUICK }}
          activeStyle={{ scale: 0.92 }}
          focusVisibleStyle={{ ...FOCUS, outlineOffset: -3 }}
        >
          <Icon name={walks.isSaved(walk) ? "saved" : "save"} size={24} color={tone.ink} />
        </Toggle>
      </View>
      <View accessibilityElementsHidden style={{ height: props.grown ? 150 : 84, marginTop: 6, pointerEvents: "none" }}>
        <Image
          src={drawProfile(walk)}
          fadeDuration={0}
          style={{ objectFit: "fill", position: "absolute", left: 0, top: 0, right: 0, bottom: 0 }}
        />
        <If when={props.page}>
          {walk.points.map((p) => (
            <View
              style={{
                position: "absolute",
                left: `${spot(walk, p).x * 100}%`,
                top: `${spot(walk, p).y * 100}%`,
                width: 9,
                height: 9,
                marginLeft: -4.5,
                marginTop: -4.5,
                borderRadius: 4.5,
                borderWidth: 2,
                borderColor: tone.hill,
                backgroundColor: tone.fill,
                opacity: props.grown ? 1 : 0,
                ...QUICK,
              }}
            />
          ))}
        </If>
      </View>
      <View style={{ pointerEvents: "none", flexDirection: "row", gap: 18, paddingHorizontal: 20, marginTop: 14 }}>
        {figures.map((figure) => (
          <Text style={{ fontSize: 15, lineHeight: 20, fontWeight: "600", color: INK, fontVariant: ["tabular-nums"], numberOfLines: 1 }}>
            {figure}
          </Text>
        ))}
      </View>
    </View>
  );
}

function WalkCard(props: { walk: Walk; walks: Walks; opening: Opening }) {
  let box: ViewRef | undefined;
  const away = () => props.opening.walk() === props.walk;
  const covered = () => props.opening.walk() !== undefined;
  let cover: ViewRef | undefined;
  return (
    <View
      ref={(r) => (box = r)}
      style={{ borderRadius: ROUND, overflow: "hidden", backgroundColor: props.walk.tone.fill, opacity: away() ? 0 : 1 }}
    >
      <Button
        ref={(r) => (cover = r)}
        hasPopup
        accessibilityLabel={`${props.walk.name}, ${length(props.walk)} km, ${climb(props.walk)} m up, ${props.walk.hours}`}
        disabled={covered()}
        onPress={() => box && cover && props.opening.open(props.walk, box, cover)}
        style={{ position: "absolute", left: 0, top: 0, right: 0, bottom: 0, borderRadius: ROUND, ...QUICK }}
        activeStyle={{ backgroundColor: "rgba(31,33,28,0.05)" }}
        focusVisibleStyle={{ ...FOCUS, outlineOffset: -3 }}
      />
      <WalkHead walk={props.walk} walks={props.walks} page={false} grown={false} live={!covered()} />
    </View>
  );
}

// ---------------------------------------------------------------------------------
// The page

function WalkPage(props: { walk: Walk; walks: Walks; opening: Opening; screen: { width: number; height: number } }) {
  const { walk, walks, opening } = props;
  const wide = () => props.screen.width > COLUMN;
  const box = (): Box => {
    if (!opening.grown()) return opening.from();
    const width = Math.min(props.screen.width, COLUMN);
    const gap = wide() ? 24 : 0;
    return { left: (props.screen.width - width) / 2, top: gap, width, height: props.screen.height - 2 * gap };
  };
  const dragged = signal(false);
  const down = opening.pulled.interpolate({ inputRange: [0, 1000], outputRange: [0, 1000], extrapolateLeft: "clamp" });

  const release = (e: PanEvent) => {
    dragged.set(false);
    const y = Math.max(0, e.value?.y ?? e.translation.y);
    // Where it would come to rest decides, so pulling back up keeps the page open.
    if (!e.cancelled && y + e.velocity.y * 0.15 > 130) opening.close(e.velocity.y);
    else springTo(opening.pulled, 0, { ...SPRING, velocity: e.velocity.y });
  };

  let first: ViewRef | undefined;
  const soon = setTimeout(() => first?.focus(), 0);
  cleanup(() => clearTimeout(soon));

  return (
    <View
      role="dialog"
      accessibilityLabel={walk.name}
      captureKeys={["escape"]}
      onKeyDown={(e) => e.key === "Escape" && opening.close()}
      onPress={opening.grown() ? undefined : () => opening.reopen()}
      style={{
        position: "absolute",
        ...box(),
        translate: [0, down],
        overflow: "hidden",
        backgroundColor: walk.tone.fill,
        borderRadius: opening.grown() && !wide() && !dragged() ? 0 : ROUND,
        transitionProperty: "border-radius",
        transitionDuration: 160,
        // The corners square off only once the page has reached the edges of the screen.
        transitionDelay: opening.grown() && !dragged() ? 200 : 0,
      }}
    >
      <View
        style={{
          position: "absolute",
          left: 0,
          right: 0,
          top: 9,
          alignItems: "center",
          opacity: opening.grown() ? 1 : 0,
          pointerEvents: "none",
          ...QUICK,
        }}
      >
        <View style={{ width: 36, height: 4, borderRadius: 2, backgroundColor: walk.tone.hill, opacity: 0.5 }} />
      </View>
      {/* The head is the handle: from there the page goes with the finger, while the text below scrolls. */}
      <View
        style={{ flexShrink: 0, cursor: opening.grown() ? "grab" : "default" }}
        panActivation={{ direction: "down", activeOffsetY: 3 }}
        pan={opening.grown() ? { y: opening.pulled } : undefined}
        onPanStart={opening.grown() ? () => dragged.set(true) : undefined}
        onPanEnd={opening.grown() ? release : undefined}
      >
        <WalkHead walk={walk} walks={walks} page grown={opening.grown()} live={opening.grown()} />
      </View>
      <Scroll
        scrollbar={false}
        bounces={false}
        style={{
          flex: 1,
          opacity: opening.grown() ? 1 : 0,
          transitionProperty: "opacity",
          transitionDuration: opening.grown() ? 220 : 120,
          transitionDelay: opening.grown() ? 60 : 0,
        }}
        contentStyle={{ paddingHorizontal: 20, paddingTop: 6, paddingBottom: 24 }}
      >
        <Text style={BODY}>{walk.about}</Text>
        <Text role="header" style={{ ...BODY, fontWeight: "600", marginTop: 22, marginBottom: 4 }}>
          The way
        </Text>
        {walk.points.map((p) => (
          <View
            accessible
            style={{ flexDirection: "row", alignItems: "center", height: 40, borderBottomWidth: 1, borderColor: "rgba(31,33,28,0.1)" }}
          >
            <Text style={{ ...NOTE, width: 62, color: walk.tone.ink }}>{p.km} km</Text>
            <Text style={{ ...BODY, flex: 1, numberOfLines: 1 }}>{p.name}</Text>
            <Text style={{ ...NOTE, color: walk.tone.ink }}>{p.height} m</Text>
          </View>
        ))}
        <Text role="header" style={{ ...BODY, fontWeight: "600", marginTop: 22, marginBottom: 6 }}>
          Good to know
        </Text>
        {walk.tips.map((tip) => (
          <Text style={{ ...BODY, marginBottom: 4 }}>{tip}</Text>
        ))}
      </Scroll>
      <View
        style={{
          flexDirection: "row",
          gap: 10,
          paddingHorizontal: 20,
          paddingTop: 12,
          paddingBottom: safeArea().bottom + 22,
          opacity: opening.grown() ? 1 : 0,
          ...QUICK,
        }}
      >
        <Button
          ref={(r) => (first = r)}
          accessibilityLabel="Close"
          onPress={() => opening.close()}
          style={{
            width: 52,
            height: 52,
            borderRadius: 26,
            alignItems: "center",
            justifyContent: "center",
            backgroundColor: "rgba(255,255,255,0.6)",
            ...QUICK,
          }}
          activeStyle={{ scale: 0.95 }}
          focusVisibleStyle={FOCUS}
        >
          <Icon name="close" size={22} color={INK} />
        </Button>
        <Button
          selected={walks.isPlanned(walk)}
          onPress={() => walks.plan(walk)}
          style={{
            flex: 1,
            height: 52,
            borderRadius: 26,
            flexDirection: "row",
            gap: 8,
            alignItems: "center",
            justifyContent: "center",
            backgroundColor: walks.isPlanned(walk) ? "rgba(255,255,255,0.6)" : walk.tone.ink,
            ...QUICK,
          }}
          activeStyle={{ scale: 0.97 }}
          focusVisibleStyle={FOCUS}
        >
          <If when={walks.isPlanned(walk)}>
            <Icon name="check" size={20} color={walk.tone.ink} />
          </If>
          <Text
            style={{
              fontSize: 16,
              lineHeight: 21,
              fontWeight: "600",
              letterSpacing: -0.2,
              color: walks.isPlanned(walk) ? walk.tone.ink : "#ffffff",
            }}
          >
            {walks.isPlanned(walk) ? "Planned for Saturday" : "Plan for Saturday"}
          </Text>
        </Button>
      </View>
    </View>
  );
}

/** Dims the list, and keeps it from scrolling while a page is to fall back into it. */
function Shade(props: { shown: boolean; busy: boolean; pulled: AnimatedNode; onPress: () => void }) {
  return (
    <View
      onPress={() => props.onPress()}
      accessibilityElementsHidden
      focusable={false}
      style={{
        position: "absolute",
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
        cursor: "default",
        pointerEvents: props.busy ? "auto" : "none",
        opacity: props.pulled.interpolate({ inputRange: [0, 420], outputRange: [1, 0.25], extrapolate: "clamp" }),
      }}
    >
      <View
        style={{
          flex: 1,
          backgroundColor: "rgba(40,38,30,0.32)",
          opacity: props.shown ? 1 : 0,
          transitionProperty: "opacity",
          transitionDuration: 260,
          transitionTimingFunction: "ease-out",
        }}
      />
    </View>
  );
}

function Weekend(props: { walks: Walk[] }) {
  const walks = createWalks(props.walks);
  const opening = createOpening();
  const screen = signal({ width: 390, height: 844 });
  return (
    <View
      onLayout={(e) => screen.set({ width: e.bounds.size.width, height: e.bounds.size.height })}
      style={{ flex: 1, overflow: "hidden", backgroundColor: PAGE }}
    >
      <Scroll
        accessibilityElementsHidden={opening.walk() !== undefined}
        style={{ flex: 1 }}
        scrollbar={false}
        contentStyle={{
          alignItems: "center",
          paddingHorizontal: 16,
          paddingTop: safeArea().top + 28,
          paddingBottom: safeArea().bottom + 28,
        }}
      >
        <View style={{ width: "100%", maxWidth: COLUMN - 32, gap: 12 }}>
          <View style={{ paddingHorizontal: 4, paddingBottom: 6 }}>
            <Text style={{ ...NOTE, fontSize: 14, color: "#686a61" }}>Saturday: dry, 14 degrees</Text>
            <Text role="header" style={{ marginTop: 3, fontSize: 30, lineHeight: 38, fontWeight: "600", letterSpacing: -0.9, color: INK }}>
              Walks nearby
            </Text>
          </View>
          {walks.walks.map((w) => (
            <WalkCard walk={w} walks={walks} opening={opening} />
          ))}
        </View>
      </Scroll>
      <Shade shown={opening.grown()} busy={opening.walk() !== undefined} onPress={() => opening.close()} pulled={opening.pulled} />
      <If when={opening.walk() !== undefined}>
        <WalkPage walk={opening.walk()!} walks={walks} opening={opening} screen={screen()} />
      </If>
    </View>
  );
}

setColorScheme("light");
mount(() => <Weekend walks={WALKS} />);
