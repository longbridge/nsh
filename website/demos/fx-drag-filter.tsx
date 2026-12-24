// Inspired by Drag to filter animation by zadriel: https://www.inspora.design/posts/drag-to-filter-animation
//
// How long a week of orders took to arrive, and when the slow ones came in.
// Drag over the chart to pick a stretch of minutes: the figures follow the
// pointer, and on release the orders picked move over to the week they belong
// to. The slider under the chart does the same from the keyboard.
//
// Every dot is one order. The chart's pale dots are one drawing that stays; the
// ones that move are views, and a transition on their `translate` carries them,
// so a new choice midway starts from where they are.
//
// What to take: `Orders` takes the orders as a prop. `summary` and `answer`
// turn a range into figures and words.
import { Canvas, cleanup, mount, reduceMotion, Scroll, setColorScheme, signal, Text, View, windowSize } from "nsh";
import { Button, Slider, type SliderRef } from "nsh/base";

const INK = "#24272b";
const SOFT = "#666b72";
const PALE = "#d9dce0";
/** Orders picked, where they came from. */
const PICKED = "#8dbcc8";
const LINE = "#e9ebee";
const ACCENT = "#0f6e84";
const FOCUS = "focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-[#0f6e84]";

const DAYS = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
const DAY_NAMES = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"];
/** The kitchen takes orders from 11 until 22. */
const OPENS = 11;
const HOURS = 11;
/** The chart: from 10 to 70 minutes, in steps of 3. */
const FIRST = 10;
const STEP = 3;
const BINS = 20;
const LAST = FIRST + STEP * BINS;

type Order = { id: number; day: number; hour: number; minutes: number; bin: number };

/** One week of an invented kitchen: busy evenings, and a Friday that got away from it. */
function week(): Order[] {
  let seed = 20261;
  const random = () => ((seed = (seed * 48271) % 2147483647), seed / 2147483647);
  const byHour = [2, 7, 8, 4, 2, 2, 4, 8, 10, 7, 3];
  const byDay = [0.72, 0.7, 0.78, 0.86, 1.28, 1.2, 0.95];
  const orders: Order[] = [];
  DAYS.forEach((_, day) =>
    byHour.forEach((usual, h) => {
      const count = Math.round(usual * byDay[day] * (0.8 + random() * 0.4));
      const load = day === 4 && h >= 7 && h <= 9 ? 21 : day === 5 && h >= 7 && h <= 9 ? 9 : h === 1 || h === 2 ? 3 : 0;
      for (let i = 0; i < count; i++) {
        const spread = (random() + random() + random() - 1.5) * 9;
        const late = random() < 0.06 ? random() * 24 : 0;
        const minutes = Math.round(Math.max(FIRST, Math.min(LAST - 1, 27 + load + spread + late)));
        orders.push({ id: orders.length, day, hour: h, minutes, bin: Math.floor((minutes - FIRST) / STEP) });
      }
    }),
  );
  return orders;
}

/** Each order's place in its column of the chart, from the bottom. */
function stack(orders: Order[]) {
  const height = new Array<number>(BINS).fill(0);
  return orders.map((order) => height[order.bin]++);
}

type Range = [number, number];
const within = (order: Order, range: Range | undefined) => range !== undefined && order.bin >= range[0] && order.bin < range[1];
const minutesOf = (bin: number) => FIRST + bin * STEP;

/** What the orders of a range have in common. */
function summary(orders: Order[], range: Range | undefined) {
  const chosen = range ? orders.filter((order) => within(order, range)) : orders;
  const sorted = chosen.map((order) => order.minutes).sort((a, b) => a - b);
  const count = chosen.length;
  const most = (values: number[], size: number) => {
    const tally = new Array<number>(size).fill(0);
    values.forEach((value) => tally[value]++);
    const top = Math.max(...tally);
    return { at: tally.indexOf(top), top };
  };
  const day = most(chosen.map((order) => order.day), 7);
  const hour = most(chosen.map((order) => order.hour), HOURS);
  const share = Math.round((count / orders.length) * 100);
  return {
    count,
    share: count === 0 ? "0%" : share === 0 ? "<1%" : `${share}%`,
    middle: count ? `${sorted[Math.floor(count / 2)]} min` : "–",
    busiest: count ? `${OPENS + hour.at}:00` : "–",
    day,
  };
}

/** The answer in words. */
function answer(orders: Order[], range: Range | undefined) {
  if (!range) return `${orders.length} orders, half of them within ${summary(orders, undefined).middle}`;
  const { count, day } = summary(orders, range);
  if (count === 0) return "No orders in this range";
  if (count === 1) return `One order, on ${DAY_NAMES[day.at]}`;
  if (day.top === count) return `All ${count} on ${DAY_NAMES[day.at]}`;
  if (day.top / count >= 0.3) return `${day.top} of these ${count} came in on ${DAY_NAMES[day.at]}`;
  return `These ${count} are spread over the week`;
}

function Figure(props: { label: string; value: string }) {
  return (
    <View style={{ flex: 1, minWidth: 0, gap: 1 }}>
      <Text style={{ fontSize: 12.5, lineHeight: 17, color: SOFT, numberOfLines: 1 }}>{props.label}</Text>
      <Text style={{ fontSize: 17, lineHeight: 23, fontWeight: "600", fontVariant: ["tabular-nums"], color: INK, numberOfLines: 1 }}>
        {props.value}
      </Text>
    </View>
  );
}

/** The chart to drag over, and the week the picked orders move to. */
function Orders(props: { orders: Order[] }) {
  const { orders } = props;
  const rank = stack(orders);
  const tallest = Math.max(...rank) + 1;
  const wide = () => windowSize().width >= 860;
  /** The width both charts are laid out in. */
  const width = () => (wide() ? 408 : Math.min(460, windowSize().width - 32 - (windowSize().width < 480 ? 28 : 48)));
  const pitch = () => (wide() ? 9 : 7);
  const dot = () => pitch() - 2;
  const column = () => width() / BINS;
  const across = () => Math.floor(column() / pitch());
  const chartHeight = () => (wide() ? 329 : Math.ceil(tallest / across()) * pitch() + 34);

  // The week: a row for each day, a cell for each hour.
  const margin = 34;
  const cell = () => (width() - margin) / HOURS;
  const inCell = () => Math.floor((cell() - 2) / pitch());
  const row = () => (wide() ? 47 : Math.ceil(9 / inCell()) * pitch() + 7);

  /** What is being picked, and what the week shows: they are the same once the pointer is up. */
  const range = signal<Range | undefined>(undefined);
  const placed = signal<Range | undefined>(undefined);
  const dragging = signal(false);
  let anchor = 0;
  let left = 0;

  const chartHome = (i: number): [number, number] => {
    const order = orders[i];
    const x = order.bin * column() + (column() - across() * pitch()) / 2 + (rank[i] % across()) * pitch();
    return [x, chartHeight() - (Math.floor(rank[i] / across()) + 1) * pitch()];
  };
  /** Where the picked orders go: packed into the hour they came in, from the left. */
  const places = () => {
    const chosen = placed();
    const filled = new Map<number, number>();
    const at = new Map<number, [number, number]>();
    const [x0, y0] = wide() ? [width() + 48, 0] : [0, chartHeight() + 92];
    orders.forEach((order) => {
      if (!within(order, chosen)) return;
      const key = order.day * HOURS + order.hour;
      const n = filled.get(key) ?? 0;
      filled.set(key, n + 1);
      at.set(order.id, [
        x0 + margin + order.hour * cell() + 2 + (n % inCell()) * pitch(),
        y0 + order.day * row() + row() - 5 - (Math.floor(n / inCell()) + 1) * pitch(),
      ]);
    });
    return at;
  };
  const spots = signal<Map<number, [number, number]>>(new Map());
  /** Orders on their way back to the chart: they stay in sight until they are there. */
  const returning = signal<Set<number>>(new Set());
  let trip = 0;
  cleanup(() => ++trip);
  let slider!: SliderRef;

  const pick = (from: number, to: number) => {
    const next: Range = [Math.min(from, to), Math.max(from, to) + 1];
    const now = range();
    if (!now || now[0] !== next[0] || now[1] !== next[1]) range.set(next);
  };
  const settle = () => {
    dragging.set(false);
    const now = range();
    if (now && now[0] === 0 && now[1] === BINS) range.set(undefined);
    placed.set(range());
    const next = places();
    const back = new Set([...spots().keys(), ...returning()].filter((id) => !next.has(id)));
    spots.set(next);
    returning.set(reduceMotion() ? new Set() : back);
    const mine = ++trip;
    setTimeout(() => {
      if (mine === trip) returning.set(new Set());
    }, 500);
  };
  const clear = () => {
    range.set(undefined);
    settle();
  };
  const binAt = (x: number) => Math.max(0, Math.min(BINS - 1, Math.floor(x / column())));
  const label = () => {
    const now = range();
    return now ? `${minutesOf(now[0])} to ${minutesOf(now[1])} min` : "";
  };
  const labelLeft = () => {
    const now = range() ?? [0, 0];
    return Math.max(0, Math.min(width() - 104, ((now[0] + now[1]) / 2) * column() - 52));
  };
  const facts = () => summary(orders, range());

  return (
    <Scroll
      style={{ flex: 1, backgroundColor: "#f4f5f6" }}
      contentStyle={{ flexGrow: 1, alignItems: "center", justifyContent: "center", paddingTop: 16, paddingBottom: 16 }}
    >
      <View
        onKeyDown={(e) => {
          if (e.key === "Escape") clear();
        }}
        style={{
          width: width() + (wide() ? width() + 48 + 56 : windowSize().width < 480 ? 28 : 48),
          padding: wide() ? 28 : windowSize().width < 480 ? 14 : 24,
          borderRadius: 18,
          backgroundColor: "#ffffff",
          boxShadow: "0 0 0 1px rgba(30,40,50,0.06), 0 10px 30px rgba(30,40,50,0.06)",
        }}
      >
        <View style={{ flexDirection: "row", alignItems: "flex-start", gap: 12 }}>
          <View style={{ flex: 1, minWidth: 0, gap: 3 }}>
            <Text style={{ fontSize: 13, lineHeight: 18, color: SOFT }}>Delivery times, last week</Text>
            <Text
              role="header"
              accessibilityLiveRegion={dragging() ? "none" : "polite"}
              style={{
                fontSize: wide() ? 22 : 18,
                lineHeight: wide() ? 29 : 24,
                fontWeight: "600",
                letterSpacing: -0.3,
                minHeight: wide() ? 29 : 48,
                color: INK,
              }}
            >
              {answer(orders, range())}
            </Text>
          </View>
          <Button
            testID="clear"
            disabled={!range()}
            onPress={() => {
              clear();
              // The button is gone now: go on from the slider.
              slider.focus();
            }}
            class={FOCUS}
            hoverStyle={{ backgroundColor: "#e9ebee" }}
            activeStyle={{ scale: 0.97 }}
            style={{
              height: 34,
              borderRadius: 9,
              justifyContent: "center",
              paddingLeft: 13,
              paddingRight: 13,
              backgroundColor: "#f1f2f4",
              opacity: range() ? 1 : 0,
              transitionProperty: "opacity",
              transitionDuration: 120,
            }}
          >
            <Text style={{ fontSize: 13.5, lineHeight: 18, fontWeight: "600", color: INK }}>Clear</Text>
          </Button>
        </View>

        <View
          style={{
            flexDirection: "row",
            gap: 12,
            marginTop: wide() ? 18 : 14,
            paddingTop: 12,
            paddingBottom: 12,
            borderTopWidth: 1,
            borderBottomWidth: 1,
            borderColor: LINE,
          }}
        >
          <Figure label="Orders" value={`${facts().count}`} />
          <Figure label="Share" value={facts().share} />
          <Figure label="Typical" value={facts().middle} />
          <Figure label="Peak hour" value={facts().busiest} />
        </View>

        <View
          style={{
            marginTop: 18,
            width: wide() ? width() * 2 + 48 : width(),
            height: wide() ? chartHeight() + 40 : chartHeight() + 92 + row() * 7 + 22,
          }}
        >
          {/* The chart. */}
          <View
            testID="chart"
            accessibilityLabel="Orders by minutes to arrive"
            onStartShouldSetResponder={() => true}
            onResponderGrant={(e) => {
              left = e.pageX - e.locationX;
              anchor = binAt(e.locationX);
              dragging.set(true);
              pick(anchor, anchor);
            }}
            onResponderMove={(e) => pick(anchor, binAt(e.pageX - left))}
            onResponderRelease={settle}
            onResponderTerminate={settle}
            style={{ position: "absolute", left: 0, top: 0, width: width(), height: chartHeight(), cursor: "crosshair" }}
          >
            <Canvas
              style={{ position: "absolute", left: 0, top: 0, width: width(), height: chartHeight(), pointerEvents: "none" }}
              draw={(cx) => {
                const now = range();
                orders.forEach((order, i) => {
                  cx.fillStyle = within(order, now) ? PICKED : PALE;
                  const [x, y] = chartHome(i);
                  cx.beginPath();
                  cx.arc(x + pitch() / 2, y + pitch() / 2, dot() / 2, 0, Math.PI * 2);
                  cx.fill();
                });
              }}
            />
            <View
              style={{
                position: "absolute",
                left: (range()?.[0] ?? 0) * column(),
                width: ((range()?.[1] ?? 0) - (range()?.[0] ?? 0)) * column(),
                top: 28,
                bottom: 0,
                borderTopLeftRadius: 6,
                borderTopRightRadius: 6,
                backgroundColor: "rgba(15,110,132,0.09)",
                opacity: range() ? 1 : 0,
                pointerEvents: "none",
              }}
            />
            <View
              style={{
                position: "absolute",
                left: labelLeft(),
                top: 0,
                width: 104,
                height: 24,
                borderRadius: 7,
                alignItems: "center",
                justifyContent: "center",
                backgroundColor: ACCENT,
                opacity: range() ? 1 : 0,
                pointerEvents: "none",
              }}
            >
              <Text style={{ fontSize: 12.5, lineHeight: 17, fontWeight: "600", fontVariant: ["tabular-nums"], color: "#ffffff" }}>
                {label()}
              </Text>
            </View>
          </View>
          <Slider
            ref={slider}
            value={range() ? [minutesOf(range()![0]), minutesOf(range()![1])] : [FIRST, LAST]}
            min={FIRST}
            max={LAST}
            step={STEP}
            startAccessibilityLabel="From minutes"
            accessibilityLabel="To minutes"
            onChange={({ value }) => {
              const [from, to] = value as [number, number];
              dragging.set(true);
              if (to > from) range.set([(from - FIRST) / STEP, (to - FIRST) / STEP]);
            }}
            onChangeEnd={settle}
            style={{ position: "absolute", left: 0, top: chartHeight() + 1, width: width(), height: 20 }}
            trackStyle={{ height: 20, justifyContent: "center" }}
            indicatorStyle={{ height: 2, borderRadius: 1, backgroundColor: PALE }}
            rangeStyle={{ height: 2, borderRadius: 1, backgroundColor: range() ? ACCENT : PALE }}
            thumbClass={FOCUS}
            thumbStyle={{
              width: 14,
              height: 14,
              borderRadius: 7,
              backgroundColor: "#ffffff",
              borderWidth: 2,
              borderColor: range() ? ACCENT : "#8b9097",
            }}
          />
          <View style={{ position: "absolute", left: 0, top: chartHeight() + 23, width: width(), height: 16, pointerEvents: "none" }}>
            {[10, 25, 40, 55, 70].map((minutes) => (
              <Text
                style={{
                  position: "absolute",
                  left: Math.max(0, Math.min(width() - 40, ((minutes - FIRST) / (LAST - FIRST)) * width() - 20)),
                  width: 40,
                  textAlign: minutes === FIRST ? "left" : minutes === LAST ? "right" : "center",
                  fontSize: 12,
                  lineHeight: 16,
                  color: SOFT,
                }}
              >
                {minutes === LAST ? "70 min" : `${minutes}`}
              </Text>
            ))}
          </View>

          {/* The week. */}
          <View
            style={{
              position: "absolute",
              left: wide() ? width() + 48 : 0,
              top: wide() ? 0 : chartHeight() + 92,
              width: width(),
              pointerEvents: "none",
            }}
          >
            {wide() ? null : (
              <Text style={{ position: "absolute", top: -27, fontSize: 12.5, lineHeight: 17, color: SOFT }}>
                {placed() ? "When they came in" : "Drag over the chart to see when they came in"}
              </Text>
            )}
            {DAYS.map((day) => (
              <View style={{ height: row(), flexDirection: "row", alignItems: "center", borderBottomWidth: 1, borderBottomColor: LINE }}>
                <Text style={{ width: margin, fontSize: 12, lineHeight: 16, color: SOFT }}>{day}</Text>
              </View>
            ))}
            <View style={{ height: 22 }}>
              {[12, 15, 18, 21].map((hour) => (
                <Text
                  style={{
                    position: "absolute",
                    left: margin + (hour - OPENS) * cell(),
                    top: 5,
                    fontSize: 12,
                    lineHeight: 16,
                    color: SOFT,
                  }}
                >{`${hour}:00`}</Text>
              ))}
            </View>
            {wide() ? (
              <View
                style={{
                  position: "absolute",
                  left: margin,
                  right: 0,
                  top: 0,
                  height: row() * 7,
                  alignItems: "center",
                  justifyContent: "center",
                  opacity: placed() ? 0 : 1,
                  transitionProperty: "opacity",
                  transitionDuration: 160,
                }}
              >
                <Text
                  style={{
                    fontSize: 13.5,
                    lineHeight: 19,
                    color: SOFT,
                    backgroundColor: "#ffffff",
                    paddingLeft: 12,
                    paddingRight: 12,
                    paddingTop: 4,
                    paddingBottom: 4,
                  }}
                >
                  Drag over the chart to see when they came in
                </Text>
              </View>
            ) : null}
          </View>

          {/* The orders. */}
          <View
            accessibilityElementsHidden
            importantForAccessibility="no-hide-descendants"
            style={{ position: "absolute", left: 0, top: 0, pointerEvents: "none" }}
          >
            {orders.map((order, i) => (
              <View
                style={{
                  position: "absolute",
                  left: 1,
                  top: 1,
                  width: dot(),
                  height: dot(),
                  borderRadius: dot() / 2,
                  backgroundColor: ACCENT,
                  opacity: within(order, range()) || spots().has(i) || returning().has(i) ? 1 : 0,
                  translate: spots().get(i) ?? chartHome(i),
                  transitionProperty: "translate",
                  transitionDuration: reduceMotion() ? 0 : 380,
                  transitionDelay: reduceMotion() ? 0 : (i % 12) * 9,
                  transitionTimingFunction: "cubic-bezier(0.22, 1, 0.36, 1)",
                }}
              />
            ))}
          </View>
        </View>
      </View>
    </Scroll>
  );
}

function App() {
  setColorScheme("light");
  return <Orders orders={week()} />;
}

mount(App);
