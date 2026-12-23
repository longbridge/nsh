// Inspired by Music app tab bar that turns into search by xezrunner: https://kitesmotion.com/a/music-app-tab-bar-that-turns-into-search-442808
//
// A kitchen app whose tab bar makes room for search. The search button grows into the
// field while the bar folds up into the tab you came from; pressing that tab brings the
// bar back and you are where you were. Search looks in every tab, the one you came from
// first.
//
// What to take: `Dock`, the bar with its two sizes, and `createSearch`, the query and the
// results. `createKitchen` holds the sample data.

import {
  cleanup,
  Image,
  type InputRef,
  type JSX,
  Keyboard,
  LayoutAnimation,
  type LayoutAnimationConfig,
  mount,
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
import { Button, Checkbox, Input, Tab, Tabs, Toggle } from "nsh/base";

// ---------------------------------------------------------------------------------
// Data

type Place = "today" | "recipes" | "shopping" | "pantry";
const PLACES: { id: Place; name: string; hint: string }[] = [
  { id: "today", name: "Today", hint: "Search the kitchen" },
  { id: "recipes", name: "Recipes", hint: "Search recipes" },
  { id: "shopping", name: "Shopping", hint: "Search your list" },
  { id: "pantry", name: "Pantry", hint: "Search the pantry" },
];

interface Recipe {
  name: string;
  minutes: number;
  with: string;
  kind: "bowl" | "pan" | "oven" | "leaf";
}
const recipe = (line: string): Recipe => {
  const [name, minutes, contents, kind] = line.split("|");
  return { name, minutes: Number(minutes), with: contents, kind: kind as Recipe["kind"] };
};
const RECIPES = [
  "Lemon orzo with peas|25|orzo, peas, lemon, feta|bowl",
  "Roast carrots and lentils|45|carrots, lentils, yoghurt|oven",
  "Tomato eggs|15|tomatoes, eggs, basil|pan",
  "Miso noodle soup|20|noodles, miso, spinach|bowl",
  "Crisp chickpea salad|20|chickpeas, cucumber, lemon|leaf",
  "Mushroom rice|35|rice, mushrooms, thyme|pan",
  "Sheet pan gnocchi|30|gnocchi, tomatoes, basil|oven",
  "Green bean salad|15|green beans, mustard, eggs|leaf",
  "Red lentil dal|35|red lentils, ginger, coconut milk|bowl",
  "Leek and potato bake|55|leeks, potatoes, cream|oven",
].map(recipe);
const WEEK = [
  ["Tonight", "Lemon orzo with peas"],
  ["Tuesday", "Mushroom rice"],
  ["Wednesday", "Miso noodle soup"],
  ["Thursday", "Tomato eggs"],
  ["Friday", "Sheet pan gnocchi"],
];
const SHOPPING = ["Lemons", "Feta", "Fresh basil", "Mushrooms", "Spinach", "Gnocchi", "Oat milk"];
const PANTRY = [
  ["Orzo", "500 g"],
  ["Red lentils", "350 g"],
  ["Chickpeas", "2 tins"],
  ["Basmati rice", "1 kg"],
  ["Miso", "Use by 12 Nov"],
  ["Coconut milk", "3 tins"],
  ["Tomatoes, chopped", "4 tins"],
  ["Mustard", "Half a jar"],
];

// ---------------------------------------------------------------------------------
// State

interface ListItem {
  name: string;
  got: boolean;
}

function createKitchen() {
  const list = signal<ListItem[]>(SHOPPING.map((name) => ({ name, got: name === "Feta" })));
  const liked = signal<string[]>(["Tomato eggs"]);
  return {
    list,
    likes: (name: string) => liked().includes(name),
    like: (name: string) => liked.set(liked().includes(name) ? liked().filter((n) => n !== name) : [...liked(), name]),
    tick: (name: string) => list.set(list().map((item) => (item.name === name ? { ...item, got: !item.got } : item))),
    listed: (name: string) => list().some((item) => item.name.toLowerCase() === name.toLowerCase()),
    add: (name: string) => list.set([...list(), { name, got: false }]),
  };
}
type Kitchen = ReturnType<typeof createKitchen>;

type Hit = { place: "recipes"; recipe: Recipe } | { place: "shopping"; name: string } | { place: "pantry"; name: string; left: string };

function createSearch(kitchen: Kitchen, here: () => Place) {
  const open = signal(false);
  const query = signal("");
  const recent = signal(["lemon", "lentils", "basil"]);
  const words = () => query().trim().toLowerCase();
  /** At the start of a word: "rice" finds "Basmati rice", "ice" does not. */
  const has = (text: string) => ` ${text.toLowerCase()}`.includes(` ${words()}`);
  return {
    open,
    query,
    recent,
    words,
    /** The results by tab, the tab the search began in first. */
    groups(): { place: Place; name: string; hits: Hit[] }[] {
      if (!words()) return [];
      const hits: Record<string, Hit[]> = {
        recipes: RECIPES.filter((r) => has(r.name) || has(r.with)).map((r) => ({ place: "recipes", recipe: r })),
        shopping: kitchen.list().filter((item) => has(item.name)).map((item) => ({ place: "shopping", name: item.name })),
        pantry: PANTRY.filter(([name]) => has(name)).map(([name, left]) => ({ place: "pantry", name, left })),
      };
      return PLACES.filter((p) => hits[p.id]?.length)
        .map((p) => ({ place: p.id, name: p.name, hits: hits[p.id] }))
        .sort((a, b) => Number(b.place === here()) - Number(a.place === here()));
    },
    remember() {
      if (words()) recent.set([words(), ...recent().filter((w) => w !== words())].slice(0, 5));
    },
  };
}
type Search = ReturnType<typeof createSearch>;

// ---------------------------------------------------------------------------------
// Look

const INK = "#241f1c";
const GRAY = "#6d655e";
const PAGE = "#faf7f3";
const LINE = "#ebe5dd";
const TOMATO = "#b33a20";
const PEACH = "#fae9e2";
const COLUMN = 480;
const EDGE = 16;
const BAR = 60;
const GAP = 8;

/** Many times a day, so it is over in 180 ms. */
const FOLD: LayoutAnimationConfig = {
  duration: 180,
  create: { type: "easeOut", property: "opacity" },
  update: { type: "bezier", bezier: [0.2, 0.9, 0.25, 1] },
  delete: { type: "easeOut", property: "opacity", duration: 90 },
};

const FOCUS: ViewStyle = { outlineWidth: 2, outlineColor: TOMATO, outlineOffset: -3 };
const QUICK: ViewStyle = {
  transitionProperty: "colors, opacity, transform",
  transitionDuration: 130,
  transitionTimingFunction: "ease-out",
};
const FLOAT: ViewStyle = { backgroundColor: "#ffffff", boxShadow: "0 0 0 1px rgba(70,45,25,0.06), 0 6px 20px rgba(70,45,25,0.14)" };
const TITLE: TextStyle = { fontSize: 16, lineHeight: 22, fontWeight: "500", letterSpacing: -0.1, color: INK, numberOfLines: 1 };
const NOTE: TextStyle = { fontSize: 13.5, lineHeight: 19, color: GRAY, numberOfLines: 1 };

const glyph = (d: string, fill = "none") =>
  `data:image/svg+xml,${encodeURIComponent(`<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24"><path d="${d}" fill="${fill}" stroke="#000" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/></svg>`)}`;
const HEART = "M12 19.5C6.5 15.8 4 12.7 4 9.3A4.2 4.2 0 0 1 12 7.5a4.2 4.2 0 0 1 8 1.8c0 3.4-2.5 6.5-8 10.2z";
const ICONS = {
  today: glyph("M5 6.5h14a1 1 0 0 1 1 1V19a1 1 0 0 1-1 1H5a1 1 0 0 1-1-1V7.5a1 1 0 0 1 1-1zM4 10.5h16M8.5 4v4M15.5 4v4M9 15.3l2 2 4-4"),
  recipes: glyph("M12 6.5C10 5 7.5 4.5 4 4.5V18c3.5 0 6 .5 8 2 2-1.5 4.5-2 8-2V4.5c-3.5 0-6 .5-8 2zM12 6.5V20"),
  shopping: glyph("M4 9.5h16l-1.7 9a1.5 1.5 0 0 1-1.5 1.2H7.2a1.5 1.5 0 0 1-1.5-1.2zM8 9.5l3-5.5M16 9.5 13 4M10 13v3.5M14 13v3.5"),
  pantry: glyph("M7.5 4h9v3h-9zM7.5 7C6 8 5.5 9.2 5.5 11v7.5A1.5 1.5 0 0 0 7 20h10a1.5 1.5 0 0 0 1.5-1.5V11c0-1.8-.5-3-2-4M5.5 12.5h13"),
  search: glyph("M11 18a7 7 0 1 0 0-14 7 7 0 0 0 0 14zM16.2 16.2 20.5 20.5"),
  clear: glyph("m8 8 8 8M16 8l-8 8"),
  check: glyph("m6 12.5 4 4L18.5 8"),
  plus: glyph("M12 6v12M6 12h12"),
  heart: glyph(HEART),
  liked: glyph(HEART, "#000"),
  bowl: glyph("M3.5 12h17c0 4-2.8 7-6 7.5h-5c-3.2-.5-6-3.5-6-7.5zM9 8.5c-1-1.3 1-2.2 0-3.5M14 8.5c-1-1.3 1-2.2 0-3.5"),
  pan: glyph("M3.5 12h12v2.5a3 3 0 0 1-3 3h-6a3 3 0 0 1-3-3zM15.5 13H21M7.5 9c-.8-1 .8-1.8 0-3M11.5 9c-.8-1 .8-1.8 0-3"),
  oven: glyph("M5 4.5h14V19.5H5zM5 9h14M8 6.8h.1M11 6.8h.1M8 12h8v4.5H8z"),
  leaf: glyph("M5 19C5 10 9.5 5.5 19.5 5 19.5 14.5 15 19 8 17.5M5 19c1.5-4 4-6.5 8-8.5"),
};

function Icon(props: { name: keyof typeof ICONS; size: number; color: string }) {
  return <Image src={ICONS[props.name]} fadeDuration={0} style={{ width: props.size, height: props.size, tintColor: props.color }} />;
}

// ---------------------------------------------------------------------------------
// Rows, the same in the tabs and in the results

/** The text with the part that was searched for in the accent colour. */
function Found(props: { text: string; words: string; style: TextStyle }) {
  const at = () => (props.words ? ` ${props.text.toLowerCase()}`.indexOf(` ${props.words}`) : -1);
  return (
    <Text style={props.style}>
      {at() < 0 ? props.text : props.text.slice(0, at())}
      <Text style={{ color: TOMATO, fontWeight: "600" }}>{at() < 0 ? "" : props.text.slice(at(), at() + props.words.length)}</Text>
      {at() < 0 ? "" : props.text.slice(at() + props.words.length)}
    </Text>
  );
}

const ROW: ViewStyle = { minHeight: 60, flexDirection: "row", alignItems: "center", gap: 13, borderBottomWidth: 1, borderColor: LINE };

function RecipeRow(props: { recipe: Recipe; kitchen: Kitchen; words: string; day?: string }) {
  return (
    <View style={ROW}>
      <View style={{ width: 40, height: 40, borderRadius: 12, alignItems: "center", justifyContent: "center", backgroundColor: PEACH }}>
        <Icon name={props.recipe.kind} size={22} color={TOMATO} />
      </View>
      <View accessible style={{ flex: 1, paddingVertical: 9 }}>
        <Found text={props.recipe.name} words={props.words} style={TITLE} />
        <Found
          text={props.day ? `${props.day} · ${props.recipe.minutes} min` : `${props.recipe.minutes} min · ${props.recipe.with}`}
          words={props.words}
          style={NOTE}
        />
      </View>
      <Toggle
        accessibilityLabel={`Favourite ${props.recipe.name}`}
        pressed={props.kitchen.likes(props.recipe.name)}
        onChange={() => props.kitchen.like(props.recipe.name)}
        style={{ width: 44, height: 44, marginRight: -11, borderRadius: 22, alignItems: "center", justifyContent: "center", ...QUICK }}
        activeStyle={{ scale: 0.92 }}
        focusVisibleStyle={FOCUS}
      >
        <Icon
          name={props.kitchen.likes(props.recipe.name) ? "liked" : "heart"}
          size={22}
          color={props.kitchen.likes(props.recipe.name) ? TOMATO : GRAY}
        />
      </Toggle>
    </View>
  );
}

function ShoppingRow(props: { name: string; kitchen: Kitchen; words: string }) {
  const got = () => props.kitchen.list().find((item) => item.name === props.name)?.got ?? false;
  return (
    <Checkbox
      checked={got()}
      onChange={() => props.kitchen.tick(props.name)}
      style={{ ...ROW, borderRadius: 4 }}
      activeStyle={{ opacity: 0.6 }}
      focusVisibleStyle={FOCUS}
    >
      <View
        style={{
          width: 24,
          height: 24,
          marginHorizontal: 8,
          borderRadius: 12,
          borderWidth: 1.5,
          alignItems: "center",
          justifyContent: "center",
          borderColor: got() ? TOMATO : "#b9aea3",
          backgroundColor: got() ? TOMATO : "#ffffff00",
          ...QUICK,
        }}
      >
        <Icon name="check" size={16} color={got() ? "#ffffff" : "#ffffff00"} />
      </View>
      <Found
        text={props.name}
        words={props.words}
        style={{ ...TITLE, color: got() ? GRAY : INK, textDecorationLine: got() ? "line-through" : "none" }}
      />
    </Checkbox>
  );
}

function PantryRow(props: { name: string; left: string; kitchen: Kitchen; words: string }) {
  const listed = () => props.kitchen.listed(props.name);
  return (
    <View style={ROW}>
      <View accessible style={{ flex: 1, paddingVertical: 9 }}>
        <Found text={props.name} words={props.words} style={TITLE} />
        <Text style={NOTE}>{props.left}</Text>
      </View>
      <Button
        accessibilityLabel={listed() ? `${props.name} is on the list` : `Add ${props.name} to the list`}
        disabled={listed()}
        onPress={() => props.kitchen.add(props.name)}
        style={{
          height: 34,
          paddingHorizontal: 13,
          borderRadius: 17,
          justifyContent: "center",
          backgroundColor: listed() ? "#faebe400" : PEACH,
          ...QUICK,
        }}
        hitSlop={5}
        activeStyle={{ scale: 0.95 }}
        focusVisibleStyle={FOCUS}
      >
        <Text style={{ fontSize: 14, fontWeight: "500", color: listed() ? GRAY : TOMATO }}>{listed() ? "On the list" : "Buy more"}</Text>
      </Button>
    </View>
  );
}

// ---------------------------------------------------------------------------------
// Pages

function Page(props: { title: string; note: string; shown: boolean; children: JSX.Element }) {
  return (
    <View
      accessibilityElementsHidden={!props.shown}
      style={{ display: props.shown ? "flex" : "none", position: "absolute", left: 0, right: 0, top: 0, bottom: 0 }}
    >
      <Scroll
        style={{ flex: 1 }}
        scrollbar={false}
        contentStyle={{
          alignItems: "center",
          paddingHorizontal: 20,
          paddingTop: safeArea().top + 28,
          paddingBottom: safeArea().bottom + BAR + 56,
        }}
      >
        <View style={{ width: "100%", maxWidth: COLUMN - 40 }}>
          <Text style={NOTE}>{props.note}</Text>
          <Text
            role="header"
            style={{ marginTop: 2, marginBottom: 8, fontSize: 30, lineHeight: 38, fontWeight: "600", letterSpacing: -0.9, color: INK }}
          >
            {props.title}
          </Text>
          {props.children}
        </View>
      </Scroll>
    </View>
  );
}

function Results(props: { search: Search; kitchen: Kitchen }) {
  const { search, kitchen } = props;
  const groups = () => search.groups();
  const listed = () => kitchen.listed(search.query().trim());
  const add = () => {
    const name = search.query().trim();
    kitchen.add(name[0].toUpperCase() + name.slice(1));
    search.remember();
  };
  return (
    <View
      role="search"
      accessibilityElementsHidden={!search.open()}
      style={{
        position: "absolute",
        left: 0,
        right: 0,
        top: 0,
        bottom: 0,
        backgroundColor: PAGE,
        opacity: search.open() ? 1 : 0,
        pointerEvents: search.open() ? "auto" : "none",
        ...QUICK,
      }}
    >
      <Scroll
        style={{ flex: 1, display: search.open() ? undefined : "none" }}
        scrollbar={false}
        keyboardShouldPersistTaps="handled"
        keyboardDismissMode="on-drag"
        contentStyle={{
          alignItems: "center",
          paddingHorizontal: 20,
          paddingTop: safeArea().top + 28,
          paddingBottom: safeArea().bottom + BAR + 56,
        }}
      >
        <View style={{ width: "100%", maxWidth: COLUMN - 40 }}>
          <If when={!search.words()}>
            <Text role="header" style={{ ...NOTE, fontWeight: "500", marginBottom: 4 }}>
              Recent
            </Text>
            {search.recent().map((word) => (
              <Button
                onPress={() => search.query.set(word)}
                style={{ ...ROW, minHeight: 50, borderRadius: 4 }}
                activeStyle={{ opacity: 0.6 }}
                focusVisibleStyle={FOCUS}
              >
                <Icon name="search" size={18} color={GRAY} />
                <Text style={TITLE}>{word}</Text>
              </Button>
            ))}
          </If>
          {groups().map((group) => (
            <View style={{ marginBottom: 22 }}>
              <Text role="header" style={{ ...NOTE, fontWeight: "500" }}>
                {group.name} · {group.hits.length}
              </Text>
              {group.hits.map((hit) =>
                hit.place === "recipes" ? (
                  <RecipeRow recipe={hit.recipe} kitchen={kitchen} words={search.words()} />
                ) : hit.place === "shopping" ? (
                  <ShoppingRow name={hit.name} kitchen={kitchen} words={search.words()} />
                ) : (
                  <PantryRow name={hit.name} left={hit.left} kitchen={kitchen} words={search.words()} />
                ),
              )}
            </View>
          ))}
          <If when={search.words() !== "" && groups().length === 0}>
            <View style={{ alignItems: "center", gap: 14, paddingTop: 72 }}>
              <Text style={{ ...TITLE, numberOfLines: 2, textAlign: "center" }}>Nothing here called “{search.query().trim()}”</Text>
              <Button
                disabled={listed()}
                onPress={add}
                style={{ height: 44, paddingHorizontal: 20, borderRadius: 22, justifyContent: "center", backgroundColor: TOMATO, ...QUICK }}
                activeStyle={{ scale: 0.97 }}
                focusVisibleStyle={{ ...FOCUS, outlineOffset: 2 }}
              >
                <Text style={{ fontSize: 15, fontWeight: "600", color: "#ffffff" }}>Add it to the shopping list</Text>
              </Button>
            </View>
          </If>
        </View>
      </Scroll>
    </View>
  );
}

// ---------------------------------------------------------------------------------
// The dock: the tab bar and search, which trade places

function Dock(props: { here: Place; search: Search; width: number; onGo: (place: Place) => void }) {
  const { search } = props;
  const open = () => search.open();
  let input: InputRef | undefined;
  const tabs: Partial<Record<Place, ViewRef>> = {};

  const long = () => props.width - BAR - GAP;
  const tab = () => (long() - 8) / PLACES.length;
  const current = () => PLACES.findIndex((p) => p.id === props.here);

  const start = () => {
    if (open()) return;
    if (!reduceMotion()) LayoutAnimation.configureNext(FOLD);
    search.open.set(true);
  };
  const leave = () => {
    if (!open()) return;
    search.remember();
    if (!reduceMotion()) LayoutAnimation.configureNext(FOLD);
    search.open.set(false);
    search.query.set("");
    Keyboard.dismiss();
  };
  let focusing: ReturnType<typeof setTimeout> | undefined;
  cleanup(() => clearTimeout(focusing));
  /** From the keyboard: the focus goes back to the tab as well, once it takes presses again. */
  const escape = () => {
    leave();
    focusing = setTimeout(() => tabs[props.here]?.focus(), 60);
  };

  return (
    <View
      onKeyDown={(e) => e.key === "Escape" && open() && escape()}
      captureKeys={open() ? ["escape"] : "none"}
      style={{ width: props.width, height: BAR }}
    >
      <View style={{ position: "absolute", left: 0, top: 0, width: open() ? BAR : long(), height: BAR, borderRadius: BAR / 2, ...FLOAT }}>
        {/* Folded, the bar is a window on the tab you came from. */}
        <View style={{ flex: 1, borderRadius: BAR / 2, overflow: "hidden" }}>
          <Tabs
            accessibilityLabel="Kitchen"
            accessibilityElementsHidden={open()}
            indicatorStyle={{ top: 0, bottom: 0, borderRadius: (BAR - 8) / 2, backgroundColor: PEACH, opacity: open() ? 0 : 1 }}
            style={{
              position: "absolute",
              left: open() ? BAR / 2 - (current() + 0.5) * tab() : 4,
              top: 4,
              width: long() - 8,
              height: BAR - 8,
              flexDirection: "row",
            }}
          >
            {PLACES.map((place) => (
              <Tab
                ref={(r) => (tabs[place.id] = r)}
                selected={props.here === place.id}
                disabled={open()}
                onPress={() => props.onGo(place.id)}
                style={{ width: tab(), height: BAR - 8, borderRadius: (BAR - 8) / 2, alignItems: "center", justifyContent: "center" }}
                focusVisibleStyle={FOCUS}
              >
                <View
                  style={{
                    translate: [0, open() ? 8 : 0],
                    opacity: open() && props.here !== place.id ? 0 : 1,
                    transitionProperty: "opacity, transform",
                    transitionDuration: 180,
                    transitionTimingFunction: "cubic-bezier(0.2, 0.9, 0.25, 1)",
                  }}
                >
                  <Icon name={place.id} size={24} color={props.here === place.id ? TOMATO : GRAY} />
                </View>
                <Text
                  style={{
                    fontSize: 11.5,
                    lineHeight: 15,
                    fontWeight: "500",
                    color: props.here === place.id ? TOMATO : GRAY,
                    opacity: open() ? 0 : 1,
                    transitionProperty: "opacity",
                    transitionDuration: 90,
                  }}
                >
                  {place.name}
                </Text>
              </Tab>
            ))}
          </Tabs>
        </View>
        <If when={open()}>
          <Button
            accessibilityLabel={`Back to ${PLACES[current()].name}`}
            onPress={leave}
            style={{ position: "absolute", left: 0, top: 0, width: BAR, height: BAR, borderRadius: BAR / 2 }}
            activeStyle={{ backgroundColor: "rgba(179,58,32,0.08)" }}
            focusVisibleStyle={FOCUS}
          />
        </If>
      </View>

      <View style={{ position: "absolute", right: 0, top: 0, width: open() ? long() : BAR, height: BAR, borderRadius: BAR / 2, ...FLOAT }}>
        <View style={{ position: "absolute", left: 18, top: 18 }}>
          <Icon name="search" size={24} color={open() ? GRAY : INK} />
        </View>
        {/* The field is always there, under the button, so the press that opens it also brings the keyboard. */}
        <Input
          ref={(r) => (input = r)}
          accessibilityLabel="Search"
          value={search.query()}
          onChange={(e) => search.query.set(e.value)}
          onFocus={start}
          onKeyPress={(e) => e.key === "Escape" && open() && escape()}
          onSubmit={() => (search.remember(), Keyboard.dismiss())}
          placeholder={PLACES[current()].hint}
          returnKeyType="search"
          autoCorrect={false}
          style={{
            position: "absolute",
            left: 52,
            right: open() ? 52 : 0,
            top: 0,
            height: BAR,
            fontSize: 16.5,
            color: INK,
            placeholderColor: GRAY,
            opacity: open() ? 1 : 0,
            transitionProperty: "opacity",
            transitionDuration: open() ? 140 : 60,
          }}
        />
        <If when={!open()}>
          <View
            focusable={false}
            accessibilityElementsHidden
            onPress={() => input?.focus()}
            style={{ position: "absolute", left: 0, top: 0, width: BAR, height: BAR, borderRadius: BAR / 2, cursor: "pointer" }}
            activeStyle={{ backgroundColor: "rgba(36,31,28,0.06)" }}
          />
        </If>
        <If when={open() && search.query() !== ""}>
          <Button
            accessibilityLabel="Clear"
            onPress={() => (search.query.set(""), input?.focus())}
            style={{
              position: "absolute",
              right: 8,
              top: 8,
              width: 44,
              height: 44,
              borderRadius: 22,
              alignItems: "center",
              justifyContent: "center",
            }}
            activeStyle={{ scale: 0.92 }}
            focusVisibleStyle={FOCUS}
          >
            <Icon name="clear" size={20} color={GRAY} />
          </Button>
        </If>
      </View>
    </View>
  );
}

function App() {
  const kitchen = createKitchen();
  const here = signal<Place>("today");
  const search = createSearch(kitchen, here);
  const width = signal(390);
  const column = () => Math.min(width(), COLUMN) - 2 * EDGE;
  const left = () => kitchen.list().filter((item) => !item.got).length;
  const byName = (name: string) => RECIPES.find((r) => r.name === name)!;
  const shown = (place: Place) => here() === place;
  return (
    <View
      onLayout={(e) => width.set(e.bounds.size.width)}
      style={{ flex: 1, backgroundColor: PAGE, paddingBottom: "env(keyboard-inset-height)" }}
    >
      <View style={{ flex: 1 }}>
        <View accessibilityElementsHidden={search.open()} style={{ flex: 1, pointerEvents: search.open() ? "none" : "auto" }}>
          <Page title="Today" note="Monday, 9 November" shown={shown("today")}>
            {WEEK.map(([day, name]) => (
              <RecipeRow recipe={byName(name)} day={day} kitchen={kitchen} words="" />
            ))}
          </Page>
          <Page title="Recipes" note={`${RECIPES.length} in your book`} shown={shown("recipes")}>
            {RECIPES.map((r) => (
              <RecipeRow recipe={r} kitchen={kitchen} words="" />
            ))}
          </Page>
          <Page title="Shopping" note={left() === 0 ? "All done" : `${left()} to get`} shown={shown("shopping")}>
            {kitchen.list().map((item) => (
              <ShoppingRow name={item.name} kitchen={kitchen} words="" />
            ))}
          </Page>
          <Page title="Pantry" note={`${PANTRY.length} things at home`} shown={shown("pantry")}>
            {PANTRY.map(([name, amount]) => (
              <PantryRow name={name} left={amount} kitchen={kitchen} words="" />
            ))}
          </Page>
        </View>
        <Results search={search} kitchen={kitchen} />
        {/* What scrolls below the dock fades out instead of running through it. */}
        <View
          style={{
            position: "absolute",
            left: 0,
            right: 0,
            bottom: 0,
            height: safeArea().bottom + BAR + 48,
            pointerEvents: "none",
            backgroundImage: "linear-gradient(0deg, #faf7f3 45%, #faf7f300)",
          }}
        />
        <View
          style={{
            position: "absolute",
            left: 0,
            right: 0,
            bottom: safeArea().bottom + 20,
            alignItems: "center",
            pointerEvents: "box-none",
          }}
        >
          <Dock here={here()} search={search} width={column()} onGo={here.set} />
        </View>
      </View>
    </View>
  );
}

setColorScheme("light");
mount(() => <App />);
