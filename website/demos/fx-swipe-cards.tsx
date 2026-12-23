// Inspired by Swipeable card stack of collections by 60fps: https://kitesmotion.com/a/swipeable-card-stack-of-collections-415995
// Inspired by Card stack you swipe through and open by Duy Luong: https://kitesmotion.com/a/card-stack-you-swipe-through-and-open-122306
//
// Six places for a weekend away, as a deck of cards. A swipe to the left sends
// the top card round to the back; a swipe to the right brings the last one
// back. A tap or a push up lets the card grow into its page, and a drag down on
// the page's picture shrinks it back under the finger.
//
// What to take: `CardDeck` below is the whole interaction and knows nothing
// about places: give it items, `renderItem` for a card and `renderPage` for
// what lies under the picture once it is open. Fingers move animated values
// that the views are bound to, so nothing runs in JS while a card moves.
import {
  type AnimatedNode,
  announce,
  Canvas,
  type CanvasRenderingContext2D,
  cleanup,
  computed,
  createAnimatedValue,
  Easing,
  effect,
  type JSX,
  keymap,
  mount,
  reduceMotion,
  safeArea,
  Scroll,
  setColorScheme,
  signal,
  Text,
  untracked,
  View,
  type ViewRef,
} from "nsh";
import { Button } from "nsh/base";

// ---- The deck ----------------------------------------------------------------

/** The keyboard's focus: close to the control, and light enough for a dark ground. */
const FOCUS = { outlineWidth: 2, outlineStyle: "solid", outlineColor: "#8fc1ff", outlineOffset: 2 } as const;

interface Box {
  width: number;
  height: number;
}

/** What a card is drawn with. A card and its open page are one view, so it is laid out at the page's width. */
interface Face extends Box {
  /** How far the page is open, 0 to 1. */
  open: AnimatedNode;
  /** How much shorter the picture is on the page than on the card. */
  shorter: number;
}

interface DeckProps<T> {
  items: T[];
  deck: Deck;
  /** The window or view the deck is in; an open page fills it, or floats over it when there is room. */
  stage: Box;
  /** The room the deck keeps clear above and below the cards. */
  above: number;
  below: number;
  label: (item: T) => string;
  /** What screen readers hear when another card comes to the top. */
  says: (item: T) => string;
  renderItem: (item: T, face: Face) => JSX.Element;
  renderPage: (item: T) => JSX.Element;
  /** What the button that closes the page looks like. */
  renderClose: () => JSX.Element;
}

/** What a screen reads from its deck and asks of it. */
type Deck = ReturnType<typeof createDeck>;

/** How much of the cards behind shows above the first, and how dark they are. */
const PEEK = [0, 13, 24, 24];
const SMALLER = [1, 0.94, 0.885, 0.85];
const DIMMED = [0, 0.34, 0.56, 0.62];
const DEPTHS = [0, 1, 2, 3];

/** Less than any platform waits for before a touch counts as a drag. */
const SLACK = 5;
const HOME = { stiffness: 320, damping: 35 };
const GROW = { stiffness: 290, damping: 34 };
const clamp = (v: number, low: number, high: number) => Math.max(low, Math.min(high, v));
const DEGREES = [-40, -30, -20, -10, 0, 10, 20, 30, 40];
const SINE = DEGREES.map((d) => Math.sin((d * Math.PI) / 180));
const COSINE = DEGREES.map((d) => 1 - Math.cos((d * Math.PI) / 180));

function createCard() {
  return {
    /** How far it is on its way: 0 on the deck, -out beside it, -2 out behind all the others. */
    way: createAnimatedValue(0),
    rise: createAnimatedValue(0),
    /** Its place in the deck, before the others' and its own way are counted. */
    slot: createAnimatedValue(0),
    /** Where it is held, from its middle, and how much it leans as it is pulled. */
    holdX: createAnimatedValue(0),
    holdY: createAnimatedValue(0),
    lean: createAnimatedValue(-0.026),
    /** The first few points of a touch, before it counts as a drag. */
    nudgeX: createAnimatedValue(0),
    nudgeY: createAnimatedValue(0),
  };
}

function createDeck(count: number) {
  const cards = Array.from({ length: count }, createCard);
  const top = signal(0);
  /** The open card, or -1; and whether its page is there to be used. */
  const opened = signal(-1);
  const paged = signal(false);
  /** Which cards lie over or under what: changed only while a card is beside the deck. */
  const layers = signal<number[]>(cards.map((_, i) => count - i));
  /** The card that was sent away last, while it can still be caught. */
  const leaving = signal(-1);
  const open = createAnimatedValue(0);
  const pull = { x: createAnimatedValue(0), y: createAnimatedValue(0), kx: createAnimatedValue(0), ky: createAnimatedValue(1) };
  const shown = createAnimatedValue(1);

  const next = (i: number) => (i + 1) % count;
  const before = (i: number) => (i + count - 1) % count;
  let out = 400;
  let layer = count + 1;
  let turn = 0;
  // Where each card is: lying still, on its way out or home, or behind the others.
  const stage: ("still" | "out" | "behind")[] = cards.map(() => "still");
  const homing = cards.map(() => false);
  const moves = cards.map(() => 0);
  const slots = cards.map(() => 0);

  const place = (i: number, slot: number) => {
    slots[i] = slot;
    cards[i].slot.set(slot);
  };
  const over = (i: number) => layers.update((all) => all.map((z, n) => (n === i ? ++layer : z)));
  /** Under all the cards that lie still, in their order. */
  const under = (i: number) => layers.update((all) => all.map((z, n) => (n === i ? Math.min(...all) - 1 : z)));

  /** Lays the deck out with card `first` on top. The one before it waits at the end of its way round, ready to be fetched back. */
  const lay = (first: number) => {
    for (const [i, card] of cards.entries()) {
      const place_ = (i - first + count) % count;
      const last = count > 1 && place_ === count - 1;
      moves[i]++;
      stage[i] = "still";
      homing[i] = false;
      card.way.set(last ? -2 * out : 0);
      card.rise.set(0);
      place(i, last ? 0 : place_ + (count > 1 ? 1 : 0));
    }
    layer = count + 1;
    layers.set(cards.map((_, i) => count - ((i - first + count) % count)));
    leaving.set(-1);
    top.set(first);
  };

  // A card at the end of its way round is drawn just as one that lies last in
  // the deck. These two change one into the other, without anything to see.
  const settle = (i: number, back: boolean) => {
    for (const n of cards.keys()) place(n, slots[n] + (n === i ? count - 1 : -1) * (back ? -1 : 1));
    cards[i].way.set(back ? -2 * out : 0);
  };

  /** Takes card `i` out beside the deck, then round behind it. */
  const fly = async (i: number, speed = 0, from = 0) => {
    const { way, rise } = cards[i];
    const mine = ++moves[i];
    homing[i] = false;
    if (stage[i] !== "behind") {
      stage[i] = "out";
      leaving.set(i);
      const left = Math.max(1, out - Math.abs(from));
      // Leaves at the finger's speed and slows down beside the deck.
      const duration = speed ? clamp((2000 * left) / Math.abs(speed), 130, 220) : 220;
      rise.spring(0, HOME);
      const { finished } = await way.timing(-out, { duration, easing: Easing.out(Easing.quad) });
      if (!finished || mine !== moves[i]) return;
      under(i);
      stage[i] = "behind";
      if (leaving() === i) leaving.set(-1);
    }
    const { finished } = await way.timing(-2 * out, { duration: 340, easing: Easing.bezier(0.3, 0.1, 0.2, 1) });
    if (finished && mine === moves[i]) rest(i);
  };
  const rest = (i: number) => {
    moves[i]++;
    stage[i] = "still";
    if (before(top()) !== i) settle(i, false);
  };
  /** Ends the way home of a card that is wanted elsewhere already; others lie over it. */
  const land = (i: number) => {
    if (stage[i] === "still" || !homing[i]) return;
    moves[i]++;
    stage[i] = "still";
    homing[i] = false;
    cards[i].way.set(0);
  };

  const forward = (speed = 0, from = 0) => {
    if (count < 2) return;
    const i = top();
    const following = next(i);
    const last = before(i);
    // Only a very short deck comes round so fast that the next card is still moving.
    if (stage[following] !== "still" && !homing[following]) {
      cards[following].way.set(-2 * out);
      moves[following]++;
      stage[following] = "still";
      if (following !== last) settle(following, false);
    }
    if (stage[last] === "still") settle(last, false);
    top.set(following);
    fly(i, speed, from);
  };

  /** Makes card `i`, which was sent away, the first again. */
  const first = (i: number) => {
    top.set(i);
    const last = before(i);
    land(last);
    if (count > 2 && stage[last] === "still") settle(last, true);
    if (leaving() === i) leaving.set(-1);
  };
  const home = async (i: number, speed = { x: 0, y: 0 }) => {
    const { way, rise } = cards[i];
    const mine = ++moves[i];
    stage[i] = "out";
    homing[i] = true;
    rise.spring(0, { ...HOME, velocity: speed.y });
    const { finished } = await way.spring(0, { ...HOME, velocity: speed.x });
    if (!finished || mine !== moves[i]) return;
    stage[i] = "still";
    homing[i] = false;
  };
  const back = async () => {
    if (count < 2) return;
    const i = before(top());
    const { way } = cards[i];
    const behind = stage[i] !== "out";
    first(i);
    homing[i] = true;
    if (behind) {
      const mine = ++moves[i];
      stage[i] = "behind";
      const { finished } = await way.timing(-out, { duration: 220, easing: Easing.out(Easing.quad) });
      if (!finished || mine !== moves[i]) return;
    }
    over(i);
    home(i);
  };

  /** Without motion the deck fades, changes and comes back. */
  const change = async (to: number) => {
    const mine = ++turn;
    await shown.timing(0, { duration: 90 });
    if (mine !== turn) return;
    lay(to);
    shown.timing(1, { duration: 160 });
  };

  const show = (speed = 0) => {
    turn++;
    opened.set(top());
    paged.set(true);
    if (reduceMotion()) {
      shown.set(0);
      open.set(1);
      shown.timing(1, { duration: 160 });
      return;
    }
    open.spring(1, { ...GROW, velocity: clamp(speed / 500, 0, 6) });
  };
  const hide = async (speed = 0) => {
    if (opened() < 0) return;
    const mine = ++turn;
    paged.set(false);
    if (reduceMotion()) {
      await shown.timing(0, { duration: 90 });
      if (mine !== turn) return;
      shut();
      shown.timing(1, { duration: 160 });
      return;
    }
    pull.x.spring(0, GROW);
    pull.y.spring(0, GROW);
    const { finished } = await open.spring(0, { ...GROW, velocity: clamp(-speed / 500, -6, 0) });
    if (finished && mine === turn) shut();
  };
  const shut = () => {
    open.set(0);
    pull.x.set(0);
    pull.y.set(0);
    paged.set(false);
    opened.set(-1);
  };

  return {
    /** The card on top. */
    top,
    /** The page is open and can be used. */
    paged,
    /** 1 while the deck shows, 0 well before a page is open: for what stands around the deck. */
    around: open.interpolate({ inputRange: [0, 0.6], outputRange: [1, 0] }),
    next: () => {
      if (paged()) return;
      if (opened() >= 0) shut();
      if (reduceMotion()) return change(next(top()));
      forward();
    },
    previous: () => {
      if (paged()) return;
      if (opened() >= 0) shut();
      if (reduceMotion()) return change(before(top()));
      back();
    },
    open: () => show(),
    close: () => hide(),
    // For the deck's own view.
    parts: {
      cards,
      opened,
      layers,
      leaving,
      open,
      pull,
      shown,
      over,
      still: (i: number) => stage[i] === "still",
      hold: (i: number) => {
        moves[i]++;
        stage[i] = "out";
        homing[i] = i === top();
        over(i);
      },
      resize: (to: number) => {
        out = to;
        lay(untracked(top));
      },
      show,
      hide,
      shut,
      /** Let go: on its way, back, or into its page. */
      release: (i: number, at: { x: number; y: number }, speed: { x: number; y: number }, wide: number) => {
        const flick = Math.abs(speed.x) > 480 && Math.abs(speed.x) > Math.abs(speed.y);
        const caught = i !== top();
        if (!caught && at.y < -24 && Math.abs(at.y) > Math.abs(at.x) && (at.y < -wide * 0.3 || speed.y < -480)) {
          home(i, speed);
          return show(-speed.y);
        }
        const goes = flick ? speed.x < 0 && at.x < 0 : at.x < -wide / 3;
        if (goes && count > 1) {
          if (reduceMotion()) return change(caught ? top() : next(i));
          return caught ? fly(i, speed.x, at.x) : forward(speed.x, at.x);
        }
        if (caught) first(i);
        home(i, speed);
        const fetches = flick ? speed.x > 0 && at.x > 0 : at.x > wide / 3;
        if (!caught && fetches && count > 1) return reduceMotion() ? change(before(i)) : back();
      },
    },
  };
}

function CardDeck<T>(props: DeckProps<T>) {
  const { parts } = props.deck;
  const { cards, open, pull } = parts;
  const count = cards.length;

  // ---- Sizes. `card` is on the screen, `page` and `face` are laid out and then scaled. ----

  const roomy = () => props.stage.width >= 700;
  const card = computed((): Box => {
    const height = Math.min(props.stage.height - props.above - props.below, 560);
    const width = Math.round(Math.min(props.stage.width - 56, 360, height / 1.2));
    return { width, height: Math.round(Math.min(height, width * 1.56)) };
  });
  const page = computed((): Box => (roomy() ? { width: 440, height: Math.min(props.stage.height - 48, 820) } : { ...props.stage }));
  const small = () => card().width / page().width;
  const face = computed((): Box => ({ width: page().width, height: Math.round(card().height / small()) }));
  const picture = () => Math.round(Math.min(face().height * 0.72, page().height * (roomy() ? 0.55 : 0.48)));
  const middle = () => props.above + (props.stage.height - props.above - props.below) / 2;
  const radius = () => Math.min(32, 22 / small());
  /** Far enough aside to pass behind the others. */
  const out = () => (roomy() ? card().width * 1.1 : (props.stage.width + card().width) / 2 + 28);
  let laid = 0;
  const fit = () => {
    if (laid !== out()) parts.resize((laid = out()));
  };
  fit();

  // ---- Where every card is, as nodes the views are bound to ----

  const nodes = computed(() => {
    fit();
    const far = out();
    const all = cards.map((c, i) => {
      const after = cards[(i + 1) % count].way;
      // The one before the top card comes out from behind as that is pulled to the right.
      const way = count > 1 ? c.way.add(after.interpolate({ inputRange: [0, far], outputRange: [0, far] })) : c.way;
      const past = way.interpolate({ inputRange: [-2 * far, -far, 0], outputRange: [1, 0.5, 0] });
      return { way, past, gone: past.interpolate({ inputRange: [0, 0.5], outputRange: [0, 1] }) };
    });
    let steps: AnimatedNode = all[0].gone;
    for (const one of all.slice(1)) steps = steps.add(one.gone);
    return all.map(({ way, past, gone }, i) => {
      const c = cards[i];
      // A drag begins after a few points and then counts them too, so the nudge gives way to it.
      const nudged = (value: AnimatedNode, by: AnimatedNode) =>
        value.add(by.mul(value.interpolate({ inputRange: [-SLACK, 0, SLACK], outputRange: [0, 1, 0] })));
      const x = nudged(
        way.interpolate({ inputRange: [-2 * far, -far, 0], outputRange: [0, -far, 0], extrapolateRight: "extend" }),
        c.nudgeX,
      );
      const turn = x.mul(c.lean);
      const sine = turn.interpolate({ inputRange: DEGREES, outputRange: SINE });
      const less = turn.interpolate({ inputRange: DEGREES, outputRange: COSINE });
      const own = past.interpolate({ inputRange: [0, 0.3, 0.5, 1], outputRange: [0, 0, 1.4, count - 1] });
      return {
        // It leans about the point it is held by, so that stays under the finger.
        x: x.add(c.holdX.mul(less)).add(c.holdY.mul(sine)),
        y: nudged(c.rise, c.nudgeY).add(c.holdY.mul(less)).sub(c.holdX.mul(sine)),
        turn,
        depth: c.slot.add(own).add(gone).sub(steps),
      };
    });
  });

  let touched: { x: number; y: number } | undefined;
  const nudge = (i: number, x: number, y: number) => {
    cards[i].nudgeX.set(x);
    cards[i].nudgeY.set(y);
  };
  const hold = (i: number, at: { x: number; y: number }) => {
    if (!parts.still(i)) return;
    const c = cards[i];
    const half = card().height / 2;
    c.holdX.set(at.x);
    c.holdY.set(at.y);
    // Pulled by its lower half the top stays behind, and the other way round.
    c.lean.set((at.y > 0 ? -1 : 1) * (0.012 + 0.026 * Math.min(1, Math.abs(at.y) / half)));
  };

  // ---- The open page: one value from the card to the page, one for the finger ----

  const LONG = 620;
  const shut = computed(() => {
    const away = open
      .interpolate({ inputRange: [0, 1], outputRange: [1, 0] })
      .add(pull.y.interpolate({ inputRange: [0, LONG], outputRange: [0, 1] }));
    return away.interpolate({ inputRange: [0, 1], outputRange: [0, 1] });
  });
  const opening = computed(() => shut().interpolate({ inputRange: [0, 1], outputRange: [1, 0] }));
  const cut = () => Math.max(0, page().height - face().height);
  const pageMiddle = () => props.stage.height / 2;
  const grab = (at: { x: number; y: number }) => {
    // What the page moves by itself as it shrinks; the rest is up to the finger.
    const shrinks = 1 - small();
    const self = middle() - pageMiddle() - shrinks * (at.y - page().height / 2) + cut() / 2;
    pull.ky.set(1 - self / LONG);
    pull.kx.set((shrinks * (at.x - page().width / 2)) / LONG);
  };
  const pose = (i: number) => {
    const { x, y, turn } = nodes()[i];
    const scale = shut().interpolate({ inputRange: [0, 1], outputRange: [1, small()] });
    const lost = shut().mul(cut());
    const finger = pull.y.interpolate({ inputRange: [0, 1], outputRange: [0, 1], extrapolateRight: "extend" });
    return [
      // Sideways it only goes once it has come loose.
      { translateX: x.add(pull.x.mul(pull.y.interpolate({ inputRange: [0, 60], outputRange: [0, 1] }))).add(finger.mul(pull.kx)) },
      { translateY: y.add(shut().mul(middle() - pageMiddle())).add(lost.mul(scale).mul(0.5)).add(finger.mul(pull.ky)) },
      { rotate: turn },
      { scale },
    ];
  };

  /** The page fills the screen: its corners are square until it is pulled. */
  const pulled = signal(false);
  const corners = () => ({
    borderRadius: roomy() || pulled() || !props.deck.paged() ? radius() : 0,
    borderCurve: "continuous",
    transitionProperty: "border-radius",
    transitionDuration: 160,
    transitionDelay: props.deck.paged() && !pulled() ? 260 : 0,
  }) as const;

  // The keyboard goes with the card into its page and back.
  const tops: ViewRef[] = [];
  let shutter: ViewRef | undefined;
  let typed = false;
  effect(() => {
    const paged = props.deck.paged();
    untracked(() => {
      if (!typed) return;
      if (paged) shutter?.focus();
      else {
        typed = false;
        tops[props.deck.top()]?.focus();
      }
    });
  });

  // Another card on top: the keyboard stays with the top card, or it is said.
  let holding = false;
  let seen = props.deck.top();
  effect(() => {
    const top = props.deck.top();
    if (top === seen) return;
    seen = top;
    untracked(() => (holding ? tops[top]?.focus() : announce(props.says(props.items[top]))));
  });

  const faceOf = (node: AnimatedNode): Face => ({ ...face(), open: node, shorter: face().height - picture() });
  const closed = createAnimatedValue(0);

  return (
    <View
      style={{
        pointerEvents: "box-none",
        position: "absolute",
        left: 0,
        top: 0,
        width: props.stage.width,
        height: props.stage.height,
        opacity: parts.shown,
      }}
    >
      <Each of={props.items}>
        {(item, index) => {
          const i = untracked(index);
          const first = () => props.deck.top() === i;
          return (
            <View
              testID={`card-${i}`}
              accessibilityElementsHidden={!first() || props.deck.paged()}
              importantForAccessibility={first() && !props.deck.paged() ? "auto" : "no-hide-descendants"}
              style={{
                pointerEvents: (first() || parts.leaving() === i) && !props.deck.paged() ? "auto" : "none",
                position: "absolute",
                left: (props.stage.width - face().width) / 2,
                top: middle() - face().height / 2,
                width: face().width,
                height: face().height,
                zIndex: parts.layers()[i] + 100,
                opacity: parts.opened() === i ? 0 : 1,
                transform: [
                  { translateX: nodes()[i].x },
                  {
                    translateY: nodes()[i].y.add(
                      nodes()[i].depth.interpolate({
                        inputRange: DEPTHS,
                        outputRange: DEPTHS.map((d) => -((1 - SMALLER[d]) * card().height) / 2 - PEEK[d]),
                      }),
                    ),
                  },
                  { rotate: nodes()[i].turn },
                  { scale: nodes()[i].depth.interpolate({ inputRange: DEPTHS, outputRange: SMALLER.map((s) => s * small()) }) },
                ],
              }}
            >
              <View
                class="group"
                role="button"
                accessibilityLabel={props.label(item())}
                focusable={first() && !props.deck.paged()}
                onFocusIn={() => (holding = true)}
                onFocusOut={() => (holding = false)}
                pan={{ x: cards[i].way, y: cards[i].rise }}
                onTouchStart={(e) => {
                  touched = { x: e.pageX, y: e.pageY };
                  hold(i, { x: (e.locationX - face().width / 2) * small(), y: (e.locationY - face().height / 2) * small() });
                }}
                onTouchMove={(e) => touched && nudge(i, e.pageX - touched.x, e.pageY - touched.y)}
                onTouchEnd={() => {
                  touched = undefined;
                  nudge(i, 0, 0);
                }}
                onPanStart={() => {
                  touched = undefined;
                  nudge(i, 0, 0);
                  parts.hold(i);
                }}
                onPanEnd={(e) =>
                  parts.release(i, { x: e.value?.x ?? 0, y: e.value?.y ?? 0 }, e.cancelled ? { x: 0, y: 0 } : e.velocity, card().width)
                }
                ref={(view: ViewRef) => (tops[i] = view)}
                onPress={(e) => {
                  if (!first()) return;
                  typed = e.clickCount === 0;
                  parts.show();
                }}
                style={{
                  flex: 1,
                  borderRadius: radius(),
                  borderCurve: "continuous",
                  boxShadow: "0 18px 44px rgba(0,0,0,0.34), 0 2px 6px rgba(0,0,0,0.22)",
                  cursor: "grab",
                }}
              >
                <View style={{ pointerEvents: "none", flex: 1, borderRadius: radius(), borderCurve: "continuous", overflow: "hidden" }}>
                  {props.renderItem(item(), faceOf(closed))}
                  <View
                    style={{
                      position: "absolute",
                      left: 0,
                      top: 0,
                      right: 0,
                      bottom: 0,
                      backgroundColor: "#0b0d12",
                      opacity: nodes()[i].depth.interpolate({ inputRange: DEPTHS, outputRange: DIMMED }),
                    }}
                  />
                </View>
                {/* Its own view: an outline is moved under the picture where the card, before its scale, fills the screen. */}
                <View
                  class="hidden group-focus-visible:flex"
                  style={{
                    pointerEvents: "none",
                    position: "absolute",
                    left: -5,
                    top: -5,
                    right: -5,
                    bottom: -5,
                    borderRadius: radius() + 5,
                    borderCurve: "continuous",
                    borderWidth: 2.5,
                    borderColor: FOCUS.outlineColor,
                  }}
                />
              </View>
            </View>
          );
        }}
      </Each>
      {parts.opened() >= 0 && (
        <View style={{ pointerEvents: "box-none", position: "absolute", left: 0, top: 0, right: 0, bottom: 0, zIndex: 100000 }}>
          <View
            focusable={false}
            onPress={() => props.deck.close()}
            style={{
              pointerEvents: props.deck.paged() ? "auto" : "none",
              position: "absolute",
              left: 0,
              top: 0,
              right: 0,
              bottom: 0,
              backgroundColor: "#0b0d12",
              opacity: opening().mul(0.72),
            }}
          />
          <View
            style={{
              pointerEvents: props.deck.paged() ? "box-none" : "none",
              position: "absolute",
              left: (props.stage.width - page().width) / 2,
              top: (props.stage.height - page().height) / 2,
              ...page(),
              transform: pose(parts.opened()),
            }}
          >
            {/* Two views that move against each other cut the page to the card's height. */}
            <View
              style={{
                pointerEvents: "box-none",
                flex: 1,
                overflow: "hidden",
                ...corners(),
                transform: [{ translateY: shut().mul(-cut()) }],
              }}
            >
              <View
                style={{
                  ...page(),
                  overflow: "hidden",
                  ...corners(),
                  backgroundColor: "#12151c",
                  transform: [{ translateY: shut().mul(cut()) }],
                }}
              >
                <View
                  style={{
                    pointerEvents: "box-none",
                    position: "absolute",
                    right: 16,
                    top: 16,
                    marginTop: "env(safe-area-inset-top)",
                    zIndex: 1,
                    opacity: opening().interpolate({ inputRange: [0.6, 1], outputRange: [0, 1] }),
                  }}
                >
                  <Button
                    ref={(view: ViewRef) => (shutter = view)}
                    accessibilityLabel="Close"
                    onPress={() => props.deck.close()}
                    activeStyle={{ scale: 0.94 }}
                    focusVisibleStyle={{ boxShadow: `0 0 0 2px #10181d, 0 0 0 4px ${FOCUS.outlineColor}, 0 0 0 6px #10181d` }}
                    style={{ borderRadius: 22 }}
                  >
                    {props.renderClose()}
                  </Button>
                </View>
                <View
                  pan={pull}
                  onTouchStart={(e) => grab({ x: e.locationX, y: e.locationY })}
                  onPanStart={() => pulled.set(true)}
                  onPanEnd={(e) => {
                    pulled.set(false);
                    const far = e.value?.y ?? 0;
                    if (!e.cancelled && (far > 120 || (far > 16 && e.velocity.y > 480))) return void parts.hide(e.velocity.y);
                    pull.x.spring(0, { ...HOME, velocity: e.velocity.x });
                    pull.y.spring(0, { ...HOME, velocity: e.velocity.y });
                  }}
                  style={{ position: "absolute", left: 0, top: 0, ...face(), cursor: "grab" }}
                >
                  <View style={{ pointerEvents: "none", flex: 1 }}>{props.renderItem(props.items[parts.opened()], faceOf(opening()))}</View>
                </View>
                <View
                  style={{
                    position: "absolute",
                    left: 0,
                    right: 0,
                    top: picture(),
                    height: page().height - picture(),
                    backgroundColor: "#12151c",
                    transform: [{ translateY: shut().mul(face().height - picture()) }],
                  }}
                >
                  {props.renderPage(props.items[parts.opened()])}
                </View>
              </View>
            </View>
          </View>
        </View>
      )}
    </View>
  );
}

// ---- The places --------------------------------------------------------------

interface Place {
  name: string;
  travel: string;
  line: string;
  /** Behind the words, and the faint tint of the screen. */
  deep: string;
  night: string;
  draw: (cx: CanvasRenderingContext2D, w: number, h: number) => void;
  /** Where what matters in the drawing begins and ends, in shares of its height: the page keeps it clear of the words. */
  view: [top: number, foot: number];
  about: string;
  facts: [string, string][];
  days: [string, string][];
}

type Point = [x: number, y: number];

/** A soft line of hills through `points`, in shares of the picture, filled down to its foot. */
function hills(cx: CanvasRenderingContext2D, w: number, h: number, color: string, points: Point[]) {
  cx.fillStyle = color;
  cx.beginPath();
  cx.moveTo(points[0][0] * w, points[0][1] * h);
  for (let i = 1; i < points.length; i++) {
    const [x0, y0] = points[i - 1];
    const [x1, y1] = points[i];
    const half = ((x0 + x1) / 2) * w;
    cx.bezierCurveTo(half, y0 * h, half, y1 * h, x1 * w, y1 * h);
  }
  cx.lineTo(w * 1.1, h * 1.01);
  cx.lineTo(-w * 0.1, h * 1.01);
  cx.closePath();
  cx.fill();
}

function sky(cx: CanvasRenderingContext2D, w: number, h: number, from: string, to: string, until = 0.7) {
  const fill = cx.createLinearGradient(0, 0, 0, h * until);
  fill.addColorStop(0, from);
  fill.addColorStop(1, to);
  cx.fillStyle = fill;
  cx.fillRect(0, 0, w, h);
}

function disc(cx: CanvasRenderingContext2D, x: number, y: number, r: number, color: string) {
  cx.fillStyle = color;
  cx.beginPath();
  cx.arc(x, y, r, 0, Math.PI * 2);
  cx.fill();
}

function shape(cx: CanvasRenderingContext2D, w: number, h: number, color: string, points: Point[]) {
  cx.fillStyle = color;
  cx.beginPath();
  points.forEach(([x, y], i) => (i ? cx.lineTo(x * w, y * h) : cx.moveTo(x * w, y * h)));
  cx.closePath();
  cx.fill();
}

const PLACES: Place[] = [
  {
    name: "Marrow Bay",
    travel: "2 h 10 by train",
    line: "Chalk cliffs and a long, quiet beach",
    deep: "#123b45",
    night: "#10191d",
    view: [0.23, 0.50],
    draw: (cx, w, h) => {
      sky(cx, w, h, "#f0d9b8", "#f6e8d2", 0.5);
      disc(cx, w * 0.30, h * 0.30, w * 0.115, "#fff6e4");
      cx.fillStyle = "#4f97a0";
      cx.fillRect(0, h * 0.44, w, h * 0.6);
      hills(cx, w, h, "#fbf4e6", [[0.50, 0.70], [0.62, 0.34], [0.80, 0.27], [1.1, 0.25]]);
      hills(cx, w, h, "#7f9a6b", [[0.60, 0.345], [0.72, 0.262], [0.88, 0.232], [1.1, 0.215]]);
      hills(cx, w, h, "#fbf4e6", [[0.52, 0.66], [0.64, 0.39], [0.82, 0.31], [1.1, 0.285]]);
      hills(cx, w, h, "#2b6c78", [[-0.1, 0.60], [0.25, 0.575], [0.65, 0.63], [1.1, 0.585]]);
      hills(cx, w, h, "#123b45", [[-0.1, 0.70], [0.30, 0.735], [0.75, 0.69], [1.1, 0.73]]);
    },
    about:
      "The train stops above the water and the path starts at the platform. Walk the cliffs on Saturday while the light is low, and leave Sunday for the beach: at low tide it is four kilometres of flat sand with nobody on it.",
    facts: [
      ["Best", "May to September"],
      ["Stay", "Rooms by the harbour"],
      ["Pack", "A wind jacket"],
    ],
    days: [
      ["Saturday", "Cliff path to the lighthouse, 9 km"],
      ["Evening", "Mussels at the harbour wall"],
      ["Sunday", "The beach at low tide, 10:40"],
    ],
  },
  {
    name: "Fernhollow",
    travel: "1 h 45 by car",
    line: "One cabin, a stove and the trees",
    deep: "#1b3a30",
    night: "#101814",
    view: [0.40, 0.63],
    draw: (cx, w, h) => {
      sky(cx, w, h, "#d5e0cd", "#edf0df", 0.45);
      hills(cx, w, h, "#a9c2a6", [[-0.1, 0.40], [0.22, 0.27], [0.58, 0.38], [1.1, 0.24]]);
      hills(cx, w, h, "#6d9579", [[-0.1, 0.46], [0.35, 0.50], [0.75, 0.40], [1.1, 0.45]]);
      const pine = (x: number, foot: number, tall: number, color: string) => {
        for (const [at, wide] of [
          [0, 0.16],
          [0.26, 0.24],
          [0.52, 0.32],
        ])
          shape(cx, w, h, color, [
            [x, foot - tall + tall * at],
            [x + tall * wide * 1.35, foot - tall * (0.52 - at)],
            [x - tall * wide * 1.35, foot - tall * (0.52 - at)],
          ]);
      };
      pine(0.12, 0.66, 0.34, "#2f5c49");
      pine(0.90, 0.68, 0.40, "#2f5c49");
      hills(cx, w, h, "#2f5c49", [[-0.1, 0.60], [0.40, 0.635], [1.1, 0.59]]);
      shape(cx, w, h, "#7a4a34", [[0.38, 0.52], [0.66, 0.52], [0.66, 0.66], [0.38, 0.66]]);
      shape(cx, w, h, "#1b3a30", [[0.52, 0.425], [0.71, 0.53], [0.33, 0.53]]);
      shape(cx, w, h, "#ffd98f", [[0.55, 0.565], [0.615, 0.565], [0.615, 0.61], [0.55, 0.61]]);
      hills(cx, w, h, "#1b3a30", [[-0.1, 0.70], [0.40, 0.645], [0.80, 0.665], [1.1, 0.63]]);
    },
    about:
      "The road ends at the gate and the last part is on foot. There is a stove, a kettle and a shelf of books that other people left behind. No signal, which is the point: tell someone where you are before you go in.",
    facts: [
      ["Best", "All year"],
      ["Stay", "The cabin, sleeps two"],
      ["Pack", "Food for two days"],
    ],
    days: [
      ["Saturday", "Light the stove, then the ridge walk"],
      ["Evening", "Soup, and the book you never finish"],
      ["Sunday", "Swim in the pool under the bridge"],
    ],
  },
  {
    name: "Castelbrun",
    travel: "3 h by train",
    line: "Red roofs, narrow streets, long lunches",
    deep: "#4a1f22",
    night: "#1a1213",
    view: [0.155, 0.58],
    draw: (cx, w, h) => {
      sky(cx, w, h, "#efc3a4", "#f8e2c8", 0.5);
      hills(cx, w, h, "#e0a084", [[-0.1, 0.42], [0.30, 0.36], [0.70, 0.43], [1.1, 0.35]]);
      const house = (x: number, top: number, wide: number, wall: string, roof: string) => {
        shape(cx, w, h, wall, [[x, top], [x + wide, top], [x + wide, 0.8], [x, 0.8]]);
        shape(cx, w, h, roof, [[x - 0.025, top], [x + wide / 2, top - 0.062], [x + wide + 0.025, top]]);
      };
      shape(cx, w, h, "#f6dcbd", [[0.565, 0.27], [0.685, 0.27], [0.685, 0.8], [0.565, 0.8]]);
      shape(cx, w, h, "#a9452f", [[0.545, 0.275], [0.625, 0.155], [0.705, 0.275]]);
      shape(cx, w, h, "#a9452f", [[0.603, 0.315], [0.647, 0.315], [0.647, 0.375], [0.603, 0.375]]);
      house(-0.06, 0.47, 0.34, "#f2cda6", "#b9533a");
      house(0.72, 0.455, 0.36, "#f2cda6", "#b9533a");
      house(0.25, 0.525, 0.36, "#f9e4c8", "#c9654a");
      house(0.02, 0.61, 0.30, "#e6b48c", "#a9452f");
      house(0.62, 0.605, 0.32, "#e6b48c", "#a9452f");
      hills(cx, w, h, "#4a1f22", [[-0.1, 0.665], [0.35, 0.70], [0.70, 0.66], [1.1, 0.69]]);
    },
    about:
      "The old town sits on a hill and is closed to cars, so the loudest thing on Sunday is the bell. Every street climbs to the same square. Book lunch, not dinner: the kitchens open at noon and nobody hurries you out.",
    facts: [
      ["Best", "April, October"],
      ["Stay", "Above the bakery"],
      ["Pack", "Shoes for cobbles"],
    ],
    days: [
      ["Saturday", "Market in the lower town until one"],
      ["Evening", "The tower, for the last light"],
      ["Sunday", "Lunch at the long table, 12:30"],
    ],
  },
  {
    name: "Lake Orvel",
    travel: "2 h 30 by train",
    line: "Cold water under old mountains",
    deep: "#17324f",
    night: "#10151c",
    view: [0.17, 0.55],
    draw: (cx, w, h) => {
      sky(cx, w, h, "#c4d6e6", "#e9eff2", 0.45);
      shape(cx, w, h, "#9db5cc", [[-0.1, 0.52], [0.22, 0.24], [0.40, 0.37], [0.66, 0.17], [1.1, 0.50], [1.1, 0.56], [-0.1, 0.56]]);
      shape(cx, w, h, "#f7fafb", [[0.66, 0.17], [0.765, 0.25], [0.70, 0.262], [0.655, 0.235], [0.60, 0.268], [0.558, 0.249]]);
      shape(cx, w, h, "#6483a5", [[-0.1, 0.40], [0.16, 0.34], [0.48, 0.55], [-0.1, 0.56]]);
      shape(cx, w, h, "#6483a5", [[1.1, 0.36], [0.90, 0.36], [0.50, 0.55], [1.1, 0.56]]);
      cx.fillStyle = "#3f678f";
      cx.fillRect(0, h * 0.545, w, h * 0.5);
      hills(cx, w, h, "#2b4f76", [[-0.1, 0.625], [0.35, 0.605], [0.72, 0.64], [1.1, 0.61]]);
      hills(cx, w, h, "#17324f", [[-0.1, 0.71], [0.30, 0.685], [0.70, 0.725], [1.1, 0.69]]);
    },
    about:
      "The lake is eighteen degrees in August and you will go in anyway. A small boat crosses four times a day to the side without a road, where the path climbs through larches to a hut that sells cake until it is gone.",
    facts: [
      ["Best", "June to September"],
      ["Stay", "Guesthouse on the shore"],
      ["Pack", "Swimwear and a jumper"],
    ],
    days: [
      ["Saturday", "First boat over, 8:15, then the hut"],
      ["Evening", "Swim from the wooden jetty"],
      ["Sunday", "Row to the island and back"],
    ],
  },
  {
    name: "Tamrit Dunes",
    travel: "3 h 40 by plane",
    line: "Warm sand and more stars than sky",
    deep: "#5c2a1e",
    night: "#1a130f",
    view: [0.19, 0.54],
    draw: (cx, w, h) => {
      sky(cx, w, h, "#f3b989", "#fae0b6", 0.5);
      disc(cx, w * 0.68, h * 0.27, w * 0.13, "#fff1d3");
      hills(cx, w, h, "#ecb273", [[-0.1, 0.44], [0.30, 0.37], [0.62, 0.45], [1.1, 0.39]]);
      hills(cx, w, h, "#d88950", [[-0.1, 0.60], [0.20, 0.55], [0.60, 0.41], [0.86, 0.53], [1.1, 0.55]]);
      hills(cx, w, h, "#a9552f", [[-0.1, 0.50], [0.16, 0.52], [0.55, 0.635], [1.1, 0.60]]);
      hills(cx, w, h, "#5c2a1e", [[-0.1, 0.72], [0.35, 0.70], [0.78, 0.645], [1.1, 0.68]]);
    },
    about:
      "You land in the afternoon and are on the sand before sunset. The camp is eight tents and one long table. Get up once in the night, walk to the top of the first dune and look up; everyone says so, and everyone is right.",
    facts: [
      ["Best", "October to March"],
      ["Stay", "Camp of eight tents"],
      ["Pack", "Something warm for the night"],
    ],
    days: [
      ["Saturday", "Over the high dune at sunset"],
      ["Evening", "Bread baked in the sand"],
      ["Sunday", "Tea at the well, then the flight"],
    ],
  },
  {
    name: "Sanna Isle",
    travel: "4 h by train and ferry",
    line: "The last ferry leaves, you stay",
    deep: "#2b2850",
    night: "#131320",
    view: [0.19, 0.51],
    draw: (cx, w, h) => {
      sky(cx, w, h, "#d9c8e6", "#f6dfe0", 0.48);
      disc(cx, w * 0.26, h * 0.25, w * 0.085, "#fffaf2");
      cx.fillStyle = "#8d86c2";
      cx.fillRect(0, h * 0.47, w, h * 0.6);
      hills(cx, w, h, "#4a4685", [[0.16, 0.50], [0.40, 0.35], [0.62, 0.315], [0.80, 0.41], [0.98, 0.50]]);
      cx.fillStyle = "#8d86c2";
      cx.fillRect(0, h * 0.498, w, h * 0.5);
      hills(cx, w, h, "#655fa3", [[-0.1, 0.60], [0.32, 0.575], [0.70, 0.615], [1.1, 0.58]]);
      hills(cx, w, h, "#2b2850", [[-0.1, 0.70], [0.32, 0.725], [0.72, 0.68], [1.1, 0.72]]);
    },
    about:
      "Forty people live here all year, and on Friday evening you count as one of them. There is one shop, one road and a bicycle for every guest. When the ferry has gone the harbour is so still that you hear the cows on the hill.",
    facts: [
      ["Best", "May to August"],
      ["Stay", "The old post office"],
      ["Pack", "Cash, the shop takes no cards"],
    ],
    days: [
      ["Saturday", "Round the island by bicycle, 14 km"],
      ["Evening", "Supper in the hall, ask at the shop"],
      ["Sunday", "The noon ferry home"],
    ],
  },
];

// ---- The screen ----------------------------------------------------------------

const INK = "#f4f5f7";
const QUIET = "#a4abb8";
const HEART = "#ff8f8f";

function Heart(props: { full: boolean; size: number; tint: string }) {
  return (
    <Canvas
      style={{ pointerEvents: "none", width: props.size, height: props.size }}
      draw={(cx, { width }) => {
        cx.scale(width / 20, width / 20);
        cx.lineWidth = 1.7;
        cx.lineJoin = "round";
        cx.strokeStyle = props.tint;
        cx.fillStyle = props.tint;
        cx.beginPath();
        cx.moveTo(10, 16.6);
        cx.bezierCurveTo(2.4, 11.4, 2.6, 4.2, 6.7, 4.2);
        cx.bezierCurveTo(8.4, 4.2, 9.5, 5.2, 10, 6.4);
        cx.bezierCurveTo(10.5, 5.2, 11.6, 4.2, 13.3, 4.2);
        cx.bezierCurveTo(17.4, 4.2, 17.6, 11.4, 10, 16.6);
        cx.closePath();
        cx.stroke();
        if (props.full) cx.fill();
      }}
    />
  );
}

/** The room the words and the dark behind them take at the foot of the picture. */
const WORDS = 180;

/** A place's card: the drawing, and the words on its dark foot. On the page the words rise with the picture's edge. */
function PlaceCard(props: { place: Place; saved: boolean; face: Face }) {
  const { place } = props;
  const lifted = (by: number) => [{ translateY: props.face.open.mul(-by) }];
  const drawing = () => {
    const { height, shorter } = props.face;
    const [top, foot] = place.view;
    return clamp(foot * height - (height - shorter - WORDS), 0, Math.min(top * height - 14, shorter));
  };
  return (
    <View
      accessibilityElementsHidden
      importantForAccessibility="no-hide-descendants"
      style={{ width: props.face.width, height: props.face.height, backgroundColor: place.deep }}
    >
      <View style={{ position: "absolute", left: 0, top: 0, transform: lifted(drawing()) }}>
        <Canvas
          draw={(cx, { width, height }) => place.draw(cx, width, height)}
          style={{ width: props.face.width, height: props.face.height }}
        />
      </View>
      <View style={{ position: "absolute", left: 0, right: 0, bottom: 0, height: 300, transform: lifted(props.face.shorter) }}>
        <View
          style={{
            position: "absolute",
            left: 0,
            right: 0,
            top: 0,
            bottom: 0,
            backgroundImage: `linear-gradient(to bottom, ${place.deep}00 32%, ${place.deep}26 38%, ${place.deep}80 44%, ${place.deep}d9 50%, ${place.deep}f2 57%, ${place.deep} 67%)`,
          }}
        />
        <View style={{ position: "absolute", left: 28, right: 28, bottom: 26, gap: 6 }}>
          <Text style={{ fontSize: 17, lineHeight: 22, fontWeight: "500", color: "#ffffffd9" }}>{place.travel}</Text>
          <Text style={{ fontSize: 36, lineHeight: 42, fontWeight: "700", letterSpacing: -0.6, color: "#ffffff" }}>{place.name}</Text>
          <Text style={{ fontSize: 18, lineHeight: 24, color: "#ffffffe0" }}>{place.line}</Text>
        </View>
      </View>
      {props.saved && (
        <View
          style={{
            position: "absolute",
            right: 22,
            top: 22,
            width: 44,
            height: 44,
            borderRadius: 22,
            alignItems: "center",
            justifyContent: "center",
            backgroundColor: place.deep,
            opacity: props.face.open.interpolate({ inputRange: [0, 0.4], outputRange: [1, 0] }),
          }}
        >
          <Heart full size={22} tint={HEART} />
        </View>
      )}
    </View>
  );
}

const press = { activeStyle: { scale: 0.97 } };
const quick = { transitionProperty: "background-color, scale", transitionDuration: 120 } as const;

/** A line through points, in a box of 20. */
const line = (cx: CanvasRenderingContext2D, points: number[]) => {
  cx.beginPath();
  cx.moveTo(points[0], points[1]);
  for (let i = 2; i < points.length; i += 2) cx.lineTo(points[i], points[i + 1]);
  cx.stroke();
};
const GLYPHS = {
  back: (cx: CanvasRenderingContext2D) => line(cx, [12.5, 5, 7.5, 10, 12.5, 15]),
  chevron: (cx: CanvasRenderingContext2D) => line(cx, [7.5, 5, 12.5, 10, 7.5, 15]),
  close: (cx: CanvasRenderingContext2D) => {
    line(cx, [5.5, 5.5, 14.5, 14.5]);
    line(cx, [14.5, 5.5, 5.5, 14.5]);
  },
};
function Icon(props: { name: keyof typeof GLYPHS; size: number; tint: string; weight: number }) {
  return (
    <Canvas
      class={props.name === "close" ? undefined : "rtl:-scale-x-100"}
      style={{ pointerEvents: "none", width: props.size, height: props.size }}
      draw={(cx, { width }) => {
        cx.scale(width / 20, width / 20);
        cx.strokeStyle = props.tint;
        cx.lineWidth = props.weight;
        cx.lineCap = "round";
        cx.lineJoin = "round";
        GLYPHS[props.name](cx);
      }}
    />
  );
}

function Round(props: { off: boolean; label: string; icon: "back" | "chevron" | "close"; onPress: () => void }) {
  return (
    <Button
      accessibilityLabel={props.label}
      focusable={!props.off}
      onPress={props.onPress}
      {...press}
      hoverStyle={{ backgroundColor: "#2a2f3a" }}
      focusVisibleStyle={FOCUS}
      style={{
        width: 52,
        height: 52,
        borderRadius: 26,
        alignItems: "center",
        justifyContent: "center",
        backgroundColor: "#20242d",
        ...quick,
      }}
    >
      <Icon name={props.icon} size={20} weight={1.8} tint={INK} />
    </Button>
  );
}

function SaveButton(props: { ref?: (view: ViewRef) => void; off?: boolean; on: boolean; onPress: () => void }) {
  return (
    <Button
      ref={(view: ViewRef) => props.ref?.(view)}
      accessibilityState={{ pressed: props.on }}
      focusable={!props.off}
      onPress={props.onPress}
      {...press}
      hoverStyle={{ backgroundColor: props.on ? "#2a2f3a" : "#ffffff" }}
      focusVisibleStyle={FOCUS}
      style={{
        height: 52,
        minWidth: 148,
        borderRadius: 26,
        paddingHorizontal: 24,
        flexDirection: "row",
        gap: 9,
        alignItems: "center",
        justifyContent: "center",
        backgroundColor: props.on ? "#20242d" : "#eceef2",
        ...quick,
      }}
    >
      <Heart full={props.on} size={20} tint={props.on ? HEART : "#14171d"} />
      <Text style={{ fontSize: 17, fontWeight: "600", color: props.on ? INK : "#14171d" }}>{props.on ? "Saved" : "Save"}</Text>
    </Button>
  );
}

function PlacePage(props: { place: Place; saved: boolean; onSave: () => void }) {
  return (
    <View style={{ flex: 1 }}>
      <Scroll style={{ flex: 1 }} contentStyle={{ padding: 28, paddingBottom: 24, gap: 26 }} fadingEdgeLength={{ end: 24 }}>
        <Text style={{ fontSize: 17, lineHeight: 26, color: "#dde0e6" }}>{props.place.about}</Text>
        <View style={{ gap: 12 }}>
          {props.place.facts.map(([name, value]) => (
            <View style={{ flexDirection: "row", gap: 16 }}>
              <Text style={{ width: 80, fontSize: 15, lineHeight: 22, color: QUIET }}>{name}</Text>
              <Text style={{ flex: 1, fontSize: 15, lineHeight: 22, color: INK }}>{value}</Text>
            </View>
          ))}
        </View>
        <View style={{ gap: 14 }}>
          <Text role="header" accessibilityLevel={2} style={{ fontSize: 19, lineHeight: 26, fontWeight: "600", color: INK }}>
            Two days
          </Text>
          {props.place.days.map(([name, value]) => (
            <View style={{ flexDirection: "row", gap: 16 }}>
              <Text style={{ width: 80, fontSize: 15, lineHeight: 22, color: QUIET }}>{name}</Text>
              <Text style={{ flex: 1, fontSize: 15, lineHeight: 22, color: INK }}>{value}</Text>
            </View>
          ))}
        </View>
      </Scroll>
      <View style={{ paddingHorizontal: 28, paddingTop: 10, paddingBottom: "calc(env(safe-area-inset-bottom) + 24px)" }}>
        <SaveButton on={props.saved} onPress={props.onSave} />
      </View>
    </View>
  );
}

function Screen(props: { stage: Box }) {
  const deck = createDeck(PLACES.length);
  const saved = signal<number[]>([]);
  /** The last change to what is saved, until it is too late to undo. */
  const notice = signal<{ text: string; before: number[] } | undefined>(undefined);
  let hiding: ReturnType<typeof setTimeout> | undefined;
  cleanup(() => clearTimeout(hiding));
  let undoing = false;
  let save: ViewRef | undefined;

  const place = () => PLACES[deck.top()];
  const isSaved = (i: number) => saved().includes(i);
  const toggle = () => {
    const i = deck.top();
    const before = saved();
    saved.set(isSaved(i) ? before.filter((n) => n !== i) : [...before, i]);
    notice.set({ text: isSaved(i) ? `${PLACES[i].name} saved` : `${PLACES[i].name} removed`, before });
    const over = () => {
      // Not while the keyboard is on Undo.
      if (undoing) hiding = setTimeout(over, 2000);
      else notice.set(undefined);
    };
    clearTimeout(hiding);
    hiding = setTimeout(over, 5000);
  };
  const undo = () => {
    const last = notice();
    if (last) saved.set(last.before);
    // The button goes: the keyboard moves on to what it changed.
    save?.focus();
    undoing = false;
    notice.set(undefined);
  };

  keymap.bind("right", () => deck.next());
  keymap.bind("left", () => deck.previous());
  keymap.bind("escape", () => deck.close());

  return (
    <View
      style={{
        flex: 1,
        backgroundColor: place().night,
        transitionProperty: "background-color",
        transitionDuration: reduceMotion() ? 0 : 400,
      }}
    >
      <View
        style={{
          position: "absolute",
          left: 28,
          right: 28,
          top: 28 + safeArea().top,
          flexDirection: "row",
          alignItems: "center",
          maxWidth: 1100,
          marginHorizontal: "auto",
          opacity: deck.around,
        }}
      >
        <View style={{ flex: 1, gap: 2 }}>
          <Text
            role="header"
            accessibilityLevel={1}
            style={{ fontSize: 26, lineHeight: 32, fontWeight: "700", letterSpacing: -0.4, color: INK }}
          >
            A weekend away
          </Text>
          <Text style={{ fontSize: 15, lineHeight: 20, color: QUIET }}>Six places, four hours at most</Text>
        </View>
        <View role="text" accessibilityLabel={`${saved().length} saved`} style={{ flexDirection: "row", alignItems: "center", gap: 7 }}>
          <Heart full={saved().length > 0} size={20} tint={saved().length > 0 ? HEART : QUIET} />
          <Text style={{ fontSize: 17, fontWeight: "600", fontVariant: ["tabular-nums"], color: saved().length > 0 ? INK : QUIET }}>
            {saved().length}
          </Text>
        </View>
      </View>

      <View
        accessibilityElementsHidden={deck.paged()}
        importantForAccessibility={deck.paged() ? "no-hide-descendants" : "auto"}
        style={{
          position: "absolute",
          left: 0,
          right: 0,
          bottom: 30 + safeArea().bottom,
          alignItems: "center",
          gap: 14,
          opacity: deck.around,
        }}
      >
        <View
          accessibilityLiveRegion="polite"
          style={{
            height: 24,
            flexDirection: "row",
            alignItems: "center",
            gap: 12,
            opacity: notice() ? 1 : 0,
            transitionProperty: "opacity",
            transitionDuration: 160,
          }}
        >
          <Text style={{ fontSize: 15, color: QUIET }}>{notice()?.text ?? ""}</Text>
          {notice() && (
            <Button
              focusable={!deck.paged()}
              hitSlop={12}
              onPress={undo}
              onFocusIn={() => (undoing = true)}
              onFocusOut={() => (undoing = false)}
              focusVisibleStyle={{ ...FOCUS, borderRadius: 4 }}
            >
              <Text style={{ fontSize: 15, fontWeight: "600", color: INK }}>Undo</Text>
            </Button>
          )}
        </View>
        <View style={{ flexDirection: "row", alignItems: "center", gap: 18 }}>
          <Round off={deck.paged()} label="Previous place" icon="back" onPress={deck.previous} />
          <SaveButton ref={(view) => (save = view)} off={deck.paged()} on={isSaved(deck.top())} onPress={toggle} />
          <Round off={deck.paged()} label="Next place" icon="chevron" onPress={deck.next} />
        </View>
      </View>

      <CardDeck
        deck={deck}
        items={PLACES}
        stage={props.stage}
        above={122 + safeArea().top}
        below={136 + safeArea().bottom}
        label={(item) => `${item.name}, ${item.travel}. Open`}
        says={(item) => `${item.name}, ${item.travel}`}
        renderItem={(item, face) => <PlaceCard place={item} saved={isSaved(PLACES.indexOf(item))} face={face} />}
        renderPage={(item) => <PlacePage place={item} saved={isSaved(PLACES.indexOf(item))} onSave={toggle} />}
        renderClose={() => (
          <View
            style={{
              width: 44,
              height: 44,
              borderRadius: 22,
              alignItems: "center",
              justifyContent: "center",
              backgroundColor: `${place().deep}d9`,
            }}
          >
            <Icon name="close" size={18} weight={1.9} tint="#ffffff" />
          </View>
        )}
      />
    </View>
  );
}

function App() {
  setColorScheme("dark");
  const stage = signal<Box>({ width: 0, height: 0 });
  // Changes once, so the screen keeps its place in the deck when the window changes size.
  const ready = computed(() => stage().width > 0 && stage().height > 0);
  return (
    <View
      style={{ flex: 1, overflow: "hidden", backgroundColor: "#0e1016" }}
      onLayout={({ bounds }) => stage.set({ width: bounds.size.width, height: bounds.size.height })}
    >
      {ready() && <Screen stage={stage()} />}
    </View>
  );
}

mount(() => <App />);
