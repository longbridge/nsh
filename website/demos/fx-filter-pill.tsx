// Inspired by Filter chips that merge into a results pill by Albia: https://kitesmotion.com/a/filter-chips-that-merge-into-a-results-pill-674397
//
// Filters that gather in one bar with the number of results. Each says how many
// results it would leave, so that no choice leads to nothing; a chosen one leaves its
// place for the bar, and its place stays, so that nothing on the page moves.
//
// What to take: `FilterChip` and `ResultBar`, which share an element for each filter,
// and `toggled`, which lets only one be chosen in a group of one. The walks are a sample.

import {
  announce,
  Canvas,
  computed,
  createAnimatedValue,
  LayoutAnimation,
  type LayoutAnimationAnimation,
  mount,
  Path2D,
  reduceMotion,
  Scroll,
  type ScrollRef,
  setColorScheme,
  signal,
  Text,
  View,
  windowSize,
} from "nsh";
import { Button, Toggle } from "nsh/base";

const INK = "#13242f";
const MUTED = "#4d6270";
const PAGE = "#e9f0f4";
const BAR = "#0e4a6e";
const PART = "#2a6a92";
const SUN = "#ffd35c";
const FOCUS = "focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-[#0e4a6e]";
const FOCUS_ON_BAR = "focus-visible:outline-2 focus-visible:outline-offset-[-2px] focus-visible:outline-[#ffd35c]";
const GLIDE: LayoutAnimationAnimation = { type: "bezier", bezier: [0.2, 0.7, 0.2, 1], duration: 240 };

export interface Filter {
  id: string;
  label: string;
}

export interface FilterGroup {
  title: string;
  /** One at a time: another choice takes the place of the first. */
  single?: boolean;
  filters: Filter[];
}

/** A cross, in a box of 20 points. */
function Cross(props: { size: number; tint: string }) {
  return (
    <Canvas
      style={{ pointerEvents: "none", width: props.size, height: props.size }}
      draw={(cx, { width }) => {
        cx.scale(width / 20, width / 20);
        cx.strokeStyle = props.tint;
        cx.lineWidth = 1.8;
        cx.lineCap = cx.lineJoin = "round";
        cx.stroke(new Path2D("M5.5 5.5 14.5 14.5M14.5 5.5 5.5 14.5"));
      }}
    />
  );
}

export function FilterChip(props: { filter: Filter; chosen: boolean; leaves: number; onToggle: () => void }) {
  const none = () => !props.chosen && props.leaves === 0;
  return (
    <Toggle
      pressed={props.chosen}
      disabled={none()}
      onChange={() => props.onToggle()}
      accessibilityLabel={props.chosen ? props.filter.label : `${props.filter.label}, ${props.leaves}`}
      class={`group rounded-xl active:scale-97 transition duration-100 ${FOCUS}`}
      style={{ height: 40, cursor: none() ? "default" : "pointer" }}
    >
      {/* The place it leaves, which keeps its width. */}
      <View
        style={{
          height: 40,
          flexDirection: "row",
          alignItems: "center",
          gap: 7,
          paddingHorizontal: 13,
          borderRadius: 12,
          borderWidth: 1,
          borderStyle: "dashed",
          borderColor: props.chosen ? "#8aa3b2" : "transparent",
        }}
      >
        <Text style={{ fontSize: 15, lineHeight: 21, color: MUTED }}>{props.filter.label}</Text>
        <Text style={{ minWidth: 17, fontSize: 13, lineHeight: 21, fontVariant: ["tabular-nums"], color: "transparent" }}>
          {String(props.leaves)}
        </Text>
      </View>
      <If when={!props.chosen}>
        <View
          sharedElement={`filter-${props.filter.id}`}
          sharedTransition={GLIDE}
          class={none() ? "bg-[#dfe8ed]" : "bg-white group-hover:bg-[#f4f9fb]"}
          style={{
            position: "absolute",
            top: 0,
            right: 0,
            bottom: 0,
            left: 0,
            flexDirection: "row",
            alignItems: "center",
            gap: 7,
            paddingHorizontal: 14,
            borderRadius: 12,
            pointerEvents: "none",
          }}
        >
          <Text style={{ fontSize: 15, lineHeight: 21, color: none() ? "#5c707d" : INK }}>{props.filter.label}</Text>
          <Text style={{ minWidth: 17, fontSize: 13, lineHeight: 21, fontVariant: ["tabular-nums"], color: none() ? "#5c707d" : MUTED }}>
            {String(props.leaves)}
          </Text>
        </View>
      </If>
    </Toggle>
  );
}

/** The number, which steps up or down a little as it changes; the old one is gone at once. */
function Count(props: { value: number }) {
  return (
    <Each of={[props.value]} key={(value: number) => value}>
      {(value: () => number) => {
        const y = createAnimatedValue(reduceMotion() ? 0 : 7);
        if (!reduceMotion()) y.timing(0, { duration: 180, easing: "easeOut" });
        return (
          <Text style={{ fontSize: 24, lineHeight: 30, fontWeight: "700", fontVariant: ["tabular-nums"], color: SUN, translate: [0, y] }}>
            {String(value())}
          </Text>
        );
      }}
    </Each>
  );
}

/** The count and what it is made of, in one piece. */
export function ResultBar(props: {
  count: number;
  noun: [one: string, many: string];
  chosen: Filter[];
  onShow: () => void;
  onRemove: (id: string) => void;
}) {
  let show: { focus(): void } | undefined;
  const noun = () => props.noun[props.count === 1 ? 0 : 1];
  return (
    <View
      role="toolbar"
      accessibilityLabel="Results"
      style={{
        flexDirection: "row",
        flexWrap: "wrap",
        alignItems: "center",
        gap: 4,
        padding: 5,
        borderRadius: 19,
        backgroundColor: BAR,
        boxShadow: "0 1px 2px rgba(8,38,56,0.2), 0 10px 26px rgba(8,38,56,0.2)",
      }}
    >
      <Button
        ref={(button) => (show = button)}
        onPress={props.onShow}
        accessibilityLabel={`Show ${props.count} ${noun()}`}
        class={`flex-row items-center rounded-[14px] px-3 hover:bg-white/10 active:bg-white/20 ${FOCUS_ON_BAR}`}
        style={{ height: 40, gap: 7, cursor: "pointer" }}
      >
        <Count value={props.count} />
        <Text style={{ fontSize: 16, lineHeight: 22, fontWeight: "600", color: "#ffffff" }}>{noun()}</Text>
      </Button>
      <Each of={props.chosen} key={(filter: Filter) => filter.id}>
        {(filter: () => Filter) => (
          <Button
            onPress={() => {
              // The button goes; the keyboard stays in the bar.
              show?.focus();
              props.onRemove(filter().id);
            }}
            accessibilityLabel={`Remove ${filter().label}`}
            class={`group rounded-[14px] active:scale-97 transition-transform duration-100 ${FOCUS_ON_BAR}`}
            style={{ height: 40, cursor: "pointer" }}
          >
            <View
              sharedElement={`filter-${filter().id}`}
              sharedTransition={GLIDE}
              class="group-hover:bg-[#23597c]"
              style={{
                height: 40,
                flexDirection: "row",
                alignItems: "center",
                gap: 6,
                paddingLeft: 13,
                paddingRight: 9,
                borderRadius: 14,
                backgroundColor: PART,
                pointerEvents: "none",
              }}
            >
              <Text style={{ fontSize: 15, lineHeight: 21, color: "#ffffff" }}>{filter().label}</Text>
              <Cross size={14} tint="#d5e6f0" />
            </View>
          </Button>
        )}
      </Each>
    </View>
  );
}

// The page: walks for the weekend.

const GROUPS: FilterGroup[] = [
  {
    title: "Length",
    single: true,
    filters: [
      { id: "short", label: "Under 6 km" },
      { id: "middle", label: "6 to 12 km" },
      { id: "long", label: "Over 12 km" },
    ],
  },
  {
    title: "Effort",
    single: true,
    filters: [
      { id: "easy", label: "Mostly flat" },
      { id: "steep", label: "Some climbing" },
    ],
  },
  {
    title: "On the way",
    filters: [
      { id: "cafe", label: "Café" },
      { id: "water", label: "By the water" },
      { id: "dogs", label: "Dogs welcome" },
      { id: "train", label: "Starts at a station" },
    ],
  },
];
const FILTERS = GROUPS.flatMap((group) => group.filters);

interface Walk {
  name: string;
  km: number;
  climb: number;
  has: string[];
}

const WALKS: Walk[] = [
  { name: "Mill Pond Loop", km: 4.2, climb: 30, has: ["cafe", "water", "dogs"] },
  { name: "Harbour to Lighthouse", km: 7.8, climb: 60, has: ["cafe", "water", "train"] },
  { name: "Fenwick Ridge", km: 13.5, climb: 620, has: ["dogs"] },
  { name: "Old Railway Path", km: 10.4, climb: 40, has: ["cafe", "dogs", "train"] },
  { name: "Heron Marsh", km: 5.1, climb: 10, has: ["water"] },
  { name: "Three Bridges", km: 9.0, climb: 90, has: ["water", "dogs", "train"] },
  { name: "Beacon Hill", km: 5.6, climb: 310, has: ["cafe", "dogs"] },
  { name: "Cider Orchards", km: 8.3, climb: 120, has: ["cafe", "dogs"] },
  { name: "Quarry Steps", km: 6.7, climb: 380, has: ["train"] },
  { name: "Long Shore", km: 16.2, climb: 70, has: ["cafe", "water", "dogs", "train"] },
  { name: "Castle and Weir", km: 11.8, climb: 340, has: ["cafe", "water"] },
  { name: "Pine Hollow", km: 3.4, climb: 45, has: ["dogs", "train"] },
];

const fits: Record<string, (walk: Walk) => boolean> = {
  short: (w) => w.km < 6,
  middle: (w) => w.km >= 6 && w.km <= 12,
  long: (w) => w.km > 12,
  easy: (w) => w.climb < 200,
  steep: (w) => w.climb >= 200,
};
const find = (chosen: string[]) => WALKS.filter((walk) => chosen.every((id) => (fits[id] ? fits[id](walk) : walk.has.includes(id))));

/** The choice with `id` turned on or off; in a group of one it takes the other's place. */
function toggled(chosen: string[], id: string): string[] {
  if (chosen.includes(id)) return chosen.filter((c) => c !== id);
  const group = GROUPS.find((g) => g.filters.some((f) => f.id === id))!;
  const rival = group.single ? chosen.findIndex((c) => group.filters.some((f) => f.id === c)) : -1;
  return rival < 0 ? [...chosen, id] : chosen.map((c, i) => (i === rival ? id : c));
}

function App() {
  setColorScheme("light");
  const chosen = signal<string[]>([]);
  const walks = computed(() => find(chosen()));
  let scroller: ScrollRef | undefined;
  let listTop = 0;

  const choose = (id: string) => {
    if (!reduceMotion()) {
      // What leaves goes at once, so that nothing moves over words still fading.
      LayoutAnimation.configureNext({
        duration: 240,
        update: { type: "bezier", bezier: [0.2, 0.7, 0.2, 1] },
        delete: { type: "linear", property: "opacity", duration: 1 },
      });
    }
    chosen.set(toggled(chosen(), id));
    announce(`${walks().length} ${walks().length === 1 ? "walk" : "walks"}`);
  };
  const wide = () => windowSize().width >= 700;

  return (
    <View style={{ flex: 1, backgroundColor: PAGE }}>
      <Scroll
        ref={(it) => (scroller = it)}
        style={{ flex: 1 }}
        contentStyle={{ alignItems: "center", paddingHorizontal: 20, paddingTop: 36, paddingBottom: 150 }}
      >
        <View style={{ width: "100%", maxWidth: 720 }}>
          <Text role="header" style={{ fontSize: 28, lineHeight: 36, fontWeight: "700", letterSpacing: -0.5, color: INK }}>
            Weekend walks
          </Text>
          <Each of={GROUPS}>
            {(group: () => FilterGroup) => (
              <View style={{ marginTop: 16, flexDirection: wide() ? "row" : "column", gap: wide() ? 0 : 6 }}>
                <Text style={{ width: 110, fontSize: 14, lineHeight: 21, paddingTop: wide() ? 9 : 0, color: MUTED }}>{group().title}</Text>
                <View style={{ flex: wide() ? 1 : undefined, flexDirection: "row", flexWrap: "wrap", gap: 8 }}>
                  <Each of={group().filters}>
                    {(filter: () => Filter) => (
                      <FilterChip
                        filter={filter()}
                        chosen={chosen().includes(filter().id)}
                        leaves={find(chosen().includes(filter().id) ? chosen() : toggled(chosen(), filter().id)).length}
                        onToggle={() => choose(filter().id)}
                      />
                    )}
                  </Each>
                </View>
              </View>
            )}
          </Each>
          <View onLayout={(e) => (listTop = e.bounds.origin.y)} style={{ marginTop: 28 }}>
            <Each of={walks()} key={(walk: Walk) => walk.name}>
              {(walk: () => Walk) => (
                <View
                  style={{
                    paddingVertical: 13,
                    borderTopWidth: 1,
                    borderTopColor: "#cbd8df",
                    flexDirection: "row",
                    alignItems: "center",
                    gap: 12,
                  }}
                >
                  <View style={{ flex: 1 }}>
                    <Text style={{ fontSize: 16, lineHeight: 23, fontWeight: "600", color: INK }}>{walk().name}</Text>
                    <Text style={{ fontSize: 14, lineHeight: 20, color: MUTED }}>
                      {walk()
                        .has.map((id) => FILTERS.find((f) => f.id === id)!.label)
                        .join(", ")}
                    </Text>
                  </View>
                  <View style={{ alignItems: "flex-end" }}>
                    <Text
                      style={{ fontSize: 16, lineHeight: 23, fontVariant: ["tabular-nums"], color: INK }}
                    >{`${walk().km.toFixed(1)} km`}</Text>
                    <Text
                      style={{ fontSize: 14, lineHeight: 20, fontVariant: ["tabular-nums"], color: MUTED }}
                    >{`${walk().climb} m up`}</Text>
                  </View>
                </View>
              )}
            </Each>
          </View>
        </View>
      </Scroll>
      <View
        style={{
          position: "absolute",
          left: 0,
          right: 0,
          bottom: 18,
          paddingHorizontal: 12,
          alignItems: "center",
          pointerEvents: "box-none",
        }}
      >
        <ResultBar
          count={walks().length}
          noun={["walk", "walks"]}
          chosen={chosen().map((id) => FILTERS.find((f) => f.id === id)!)}
          onShow={() => scroller?.scrollTo({ y: listTop, animated: !reduceMotion() })}
          onRemove={choose}
        />
      </View>
    </View>
  );
}

mount(App);
