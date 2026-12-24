// Inspired by Cascading folder menus by David Oti: https://www.inspora.design/posts/cascading-folder-menus
//
// Papers to file, and a cabinet that opens under them. Held over a folder, the
// row itself rises and becomes the head of an open sheet; the sheets under it
// keep their heads in sight, so the way back is always there. A paper can be
// let go on a closed folder, on an open sheet or on any head. Without a drag,
// pick a paper by click or key, open folders the same way and press File here.
//
// What to take: `createCabinet` is the state (what is open, what lies where,
// undo). `Sheet` shows one level and holds the next one inside it, so a whole
// branch moves as one. The drags are the view's own drag and drop props.
import {
  type AnimatedValue,
  announce,
  Canvas,
  cleanup,
  createAnimatedValue,
  Easing,
  LayoutAnimation,
  mount,
  Path2D,
  platform,
  reduceMotion,
  Scroll,
  setColorScheme,
  signal,
  type Signal,
  Text,
  View,
  type ViewRef,
  windowSize,
} from "nsh";
import { Button } from "nsh/base";

// ---- State -----------------------------------------------------------------

interface Paper {
  id: number;
  name: string;
  from: string;
  date: string;
}

interface Hue {
  icon: string;
  head: string;
  sheet: string;
}

/** Line icons in a box of 20 points. */
const ICONS = {
  folder: "M2.5 6V15L3.5 16H16.5L17.5 15V7.5L16.5 6.5H9.5L8 4.5H3.5L2.5 6",
  layers: "M10 3 17 7 10 11 3 7 10 3M3 10.5 10 14.5 17 10.5M3 14 10 18 17 14",
  lock: "M6 9H14A2 2 0 0 1 16 11V15.5A2 2 0 0 1 14 17.5H6A2 2 0 0 1 4 15.5V11A2 2 0 0 1 6 9ZM6.5 9V6.5A3.5 3.5 0 0 1 13.5 6.5V9",
  "chevron-up": "M5 12.5 10 7.5 15 12.5",
  "chevron-down": "M5 7.5 10 12.5 15 7.5",
};
type IconName = keyof typeof ICONS;

function Icon(props: { name: IconName; size: number; tint: string }) {
  return (
    <Canvas
      style={{ pointerEvents: "none", width: props.size, height: props.size }}
      draw={(cx, { width }) => {
        cx.scale(width / 20, width / 20);
        cx.strokeStyle = props.tint;
        cx.lineWidth = 1.6;
        cx.lineCap = cx.lineJoin = "round";
        cx.stroke(new Path2D(ICONS[props.name]));
      }}
    />
  );
}

interface Folder {
  id: number;
  name: string;
  icon: IconName;
  hue: Hue;
  folders: Folder[];
  papers: Signal<Paper[]>;
  /** Can be read, takes nothing more. */
  closed?: boolean;
}

/** One open folder. `lift` is how far its sheet is from its place, in points. */
interface Level {
  folder: Folder;
  lift: AnimatedValue;
  /** The place of its row, where the sheet comes from and goes back to. */
  row: number;
}

const ROW = 46;
const RISE = 230;
/** How long a paper is held over a folder before it opens. */
const HOLD = 480;

function createCabinet(root: Folder, inbox: Signal<Paper[]>) {
  const levels = signal<Level[]>([{ folder: root, lift: createAnimatedValue(0), row: 0 }]);
  /** The level in front. Sheets above it are on their way down. */
  const depth = signal(0);
  const picked = signal<Paper | undefined>(undefined);
  const last = signal<{ paper: Paper; from: Signal<Paper[]>; index: number; to: Folder } | undefined>(undefined);
  const problem = signal("");
  /** Where a paper was let go on a sheet, from its top: its row starts there. */
  let landing: { id: number; y: number } | undefined;
  let openedAt = 0;
  let timer: ReturnType<typeof setTimeout> | undefined;
  cleanup(() => clearTimeout(timer));

  const move = (value: AnimatedValue, to: number) =>
    value.timing(to, { duration: reduceMotion() ? 0 : RISE, easing: Easing.out(Easing.cubic) });
  const all = (folder: Folder): Signal<Paper[]>[] => [folder.papers, ...folder.folders.flatMap(all)];
  const pathTo = (to: Folder, at = root): string[] | undefined => {
    if (at === to) return [at.name];
    for (const next of at.folders) {
      const path = pathTo(to, next);
      if (path) return at === root ? path : [at.name, ...path];
    }
  };
  const holder = (paper: Paper) => [inbox, ...all(root)].find((papers) => papers().some((p) => p.id === paper.id));

  /** The rows of the folders, to give the keyboard focus back to. */
  const rows = new Map<number, ViewRef>();

  return {
    levels, depth, picked, last, problem, rows,
    where: (folder: Folder) => pathTo(folder)?.join(" / ") ?? folder.name,
    current: () => levels()[depth()]!.folder,
    /** How long the sheets still move, in ms. */
    moving: () => Math.max(0, openedAt + RISE + 60 - Date.now()),
    open(folder: Folder, at: number, row: number) {
      clearTimeout(timer);
      openedAt = Date.now();
      problem.set("");
      let level = levels()[at + 1];
      if (level?.folder !== folder) {
        level = { folder, lift: createAnimatedValue(row), row };
        levels.set([...levels().slice(0, at + 1), level]);
      }
      depth.set(at + 1);
      move(level.lift, 0);
      announce(`${folder.name} is open`);
    },
    back(to: number) {
      const level = levels()[to + 1];
      if (to >= depth() || !level) return;
      clearTimeout(timer);
      openedAt = Date.now();
      depth.set(to);
      move(level.lift, level.row);
      timer = setTimeout(() => levels.set(levels().slice(0, to + 1)), reduceMotion() ? 0 : RISE);
    },
    /** Closes the sheets down to one, and gives its folder's row the focus. */
    shut(to: number) {
      const { folder } = levels()[to + 1]!;
      this.back(to);
      setTimeout(() => rows.get(folder.id)?.focus(), 0);
    },
    file(paper: Paper, to: Folder, y?: number) {
      problem.set("");
      if (to.closed) {
        problem.set(`${to.name} is closed. Nothing was moved.`);
        announce(problem());
        return;
      }
      const from = holder(paper);
      if (!from || from === to.papers) return;
      const index = from().findIndex((p) => p.id === paper.id);
      shift();
      landing = y === undefined ? undefined : { id: paper.id, y };
      from.set(from().filter((p) => p.id !== paper.id));
      to.papers.set([paper, ...to.papers()]);
      last.set({ paper, from, index, to });
      // Filing by click goes on with the next paper.
      if (picked()) picked.set(inbox()[Math.min(index, inbox().length - 1)]);
      announce(`${paper.name} is in ${to.name}`);
    },
    undo() {
      const done = last();
      if (!done) return;
      shift();
      done.to.papers.set(done.to.papers().filter((p) => p.id !== done.paper.id));
      done.from.set([...done.from().slice(0, done.index), done.paper, ...done.from().slice(done.index)]);
      last.set(undefined);
      announce(`${done.paper.name} is back`);
    },
    landed(id: number) {
      const at = landing?.id === id ? landing : undefined;
      if (at) landing = undefined;
      return at;
    },
  };
}

/** The rows around a change move to their new places. */
const shift = () => !reduceMotion() && LayoutAnimation.configureNext({ duration: 200, update: { type: "easeOut" } });

type Cabinet = ReturnType<typeof createCabinet>;

// ---- Small parts -----------------------------------------------------------

const INK = "#20222b";
const MUTED = "#5b5f6d";
const BLUE = "#2b57c8";
const FOCUS = { outlineWidth: 2, outlineColor: BLUE, outlineOffset: -2 } as const;

function Label(props: { children: string; muted?: boolean; strong?: boolean; small?: boolean; color?: string }) {
  return (
    <Text
      style={{
        fontSize: props.small ? 12 : 14,
        lineHeight: props.small ? 16 : 20,
        fontWeight: props.strong ? "600" : "400",
        color: props.color ?? (props.muted ? MUTED : INK),
        numberOfLines: 1,
      }}
    >
      {props.children}
    </Text>
  );
}

/** A sheet of paper with its corner folded. */
function PaperMark() {
  return (
    <View
      style={{
        width: 22,
        height: 28,
        borderRadius: 3,
        borderTopRightRadius: 9,
        backgroundColor: "#ffffff",
        boxShadow: "0 0 0 1px #20222b38",
        paddingTop: 10,
        paddingHorizontal: 5,
        gap: 3,
      }}
    >
      <View style={{ height: 1.5, backgroundColor: "#a9adba" }} />
      <View style={{ height: 1.5, backgroundColor: "#a9adba" }} />
      <View style={{ height: 1.5, width: 7, backgroundColor: "#a9adba" }} />
    </View>
  );
}

/** What follows the pointer: beside it, so the folder under it stays in sight. */
function Held(props: { paper: Paper }) {
  return (
    <View style={{ paddingLeft: 12, paddingTop: 10 }}>
      <View
        style={{
          flexDirection: "row",
          alignItems: "center",
          gap: 10,
          paddingVertical: 8,
          paddingLeft: 10,
          paddingRight: 14,
          borderRadius: 9,
          backgroundColor: "#ffffff",
          maxWidth: 240,
          boxShadow: "0 0 0 1px #20222b1f, 0 10px 22px -8px #20222b66",
        }}
      >
        <PaperMark />
        <View style={{ flexShrink: 1 }}><Label strong>{props.paper.name}</Label></View>
      </View>
    </View>
  );
}

// ---- The cabinet -----------------------------------------------------------

/**
 * Runs `open` once a paper was held over a view for a while. A sheet that
 * comes up under a pointer at rest does not count: the pointer has to move.
 */
function createHold(cabinet: Cabinet, open: () => void, onStart?: () => void) {
  let timer: ReturnType<typeof setTimeout> | undefined;
  let came: number | undefined;
  const stop = () => {
    clearTimeout(timer);
    timer = came = undefined;
  };
  cleanup(stop);
  return {
    stop,
    over(x: number) {
      const wait = cabinet.moving();
      came ??= wait ? x : NaN;
      if (timer || came === x) return;
      timer = setTimeout(() => {
        onStart?.();
        timer = setTimeout(() => {
          stop();
          open();
        }, HOLD);
      }, wait);
    },
  };
}

/** A folder in a sheet. Held over, it fills and opens. */
function FolderRow(props: { cabinet: Cabinet; folder: Folder; level: number; row: number; scrolled: () => number }) {
  const { cabinet, folder } = props;
  const over = signal(false);
  const fill = createAnimatedValue(0);
  const flash = createAnimatedValue(0);
  const open = () => cabinet.open(folder, props.level, Math.max(0, props.row * ROW - props.scrolled()));
  const hold = createHold(
    cabinet,
    () => {
      rest();
      open();
    },
    () => fill.timing(1, { duration: HOLD, easing: "linear" }),
  );
  const rest = () => {
    hold.stop();
    over.set(false);
    fill.set(0);
  };
  const drop = ({ value }: { value: unknown }) => {
    rest();
    cabinet.file(value as Paper, folder);
    if (folder.closed || reduceMotion()) return;
    flash.set(1);
    flash.timing(0, { duration: 500 });
  };
  const count = () => folder.folders.length + folder.papers().length;
  const front = () => cabinet.depth() === props.level;

  return (
    <View
      onDragOver={({ x }) => {
        over.set(true);
        if (!folder.closed && front()) hold.over(x);
      }}
      onDragLeave={rest}
      // A covered row still lies under the open sheet: only the front one takes drops.
      onDrop={front() ? drop : undefined}
      style={{ height: ROW }}
    >
      <Button
        ref={(view: ViewRef) => cabinet.rows.set(folder.id, view)}
        onPress={open}
        focusable={front()}
        accessibilityLabel={`${folder.name}, ${count()} inside${folder.closed ? ", closed" : ""}`}
        hoverStyle={{ backgroundColor: "#20222b0a" }}
        activeStyle={{ backgroundColor: "#20222b14" }}
        focusVisibleStyle={FOCUS}
        style={{
          height: ROW,
          flexDirection: "row",
          alignItems: "center",
          gap: 12,
          paddingHorizontal: 16,
          backgroundColor: over() ? folder.hue.head : "#ffffff00",
        }}
      >
        <View
          style={{
            position: "absolute",
            left: 0,
            top: 0,
            bottom: 0,
            width: "100%",
            transformOrigin: "left",
            backgroundColor: folder.hue.icon,
            opacity: 0.16,
            transform: [{ scaleX: fill }],
          }}
        />
        <View
          style={{
            position: "absolute",
            left: 0,
            top: 0,
            bottom: 0,
            width: "100%",
            backgroundColor: folder.hue.icon,
            opacity: flash.interpolate({ inputRange: [0, 1], outputRange: [0, 0.22] }),
          }}
        />
        <Icon name={folder.icon} size={20} tint={folder.hue.icon} />
        <View style={{ flex: 1 }}><Label>{folder.name}</Label></View>
        <Label small muted={!over()}>{folder.closed ? "Closed" : over() ? "Let go to file" : `${count()}`}</Label>
      </Button>
    </View>
  );
}

/** A paper in a sheet. One that was just let go comes from the pointer. */
function PaperRow(props: { cabinet: Cabinet; paper: Paper; row: number; fresh: boolean }) {
  const at = props.cabinet.landed(props.paper.id);
  const away = createAnimatedValue(at && !reduceMotion() ? 1 : 0);
  if (at) away.spring(0, { stiffness: 320, damping: 34 });
  const from = at ? Math.max(0, at.y - ROW / 2 - props.row * ROW) : 0;
  return (
    <View
      dragValue={props.paper}
      dragPreview={<Held paper={props.paper} />}
      class="data-dragging:opacity-40"
      style={{
        height: ROW,
        cursor: "grab",
        zIndex: props.fresh ? 1 : 0,
        translate: [0, away.interpolate({ inputRange: [0, 1], outputRange: [0, from] })],
      }}
    >
      <View
        style={{
          height: ROW,
          flexDirection: "row",
          alignItems: "center",
          gap: 12,
          paddingHorizontal: 16,
          backgroundColor: props.fresh ? "#ffffff" : "#ffffff00",
          transitionProperty: "colors",
          transitionDuration: 250,
        }}
      >
        <PaperMark />
        <View style={{ flex: 1 }}><Label strong={props.fresh}>{props.paper.name}</Label></View>
        <Label small muted>{props.fresh ? "Just now" : props.paper.date}</Label>
      </View>
    </View>
  );
}

/** One open folder: its head, what is in it, and the next open folder. */
function Sheet(props: { cabinet: Cabinet; level: Level; index: number }) {
  const { cabinet, level } = props;
  const { folder } = level;
  const front = () => cabinet.depth() === props.index;
  const covered = () => cabinet.depth() > props.index;
  const over = signal<"" | "head" | "body">("");
  let scrolled = 0;
  const hold = createHold(cabinet, () => {
    leave();
    cabinet.back(props.index);
  });
  const leave = () => {
    hold.stop();
    over.set("");
  };

  // The newest papers come first, above the folders, where they were let go.
  const fresh = (paper: Paper) => cabinet.last()?.paper.id === paper.id && cabinet.last()?.to === folder;
  const rows = () => [...folder.papers().filter(fresh), ...folder.folders, ...folder.papers().filter((paper) => !fresh(paper))];
  const drop = (value: unknown, y?: number) => {
    leave();
    cabinet.file(value as Paper, folder, y);
  };
  const press = () => {
    if (!covered() && !front()) {
      // On its way down: up again.
      cabinet.open(folder, props.index - 1, level.row);
      return;
    }
    cabinet.shut(covered() ? props.index : props.index - 1);
  };
  const canFile = () => front() && !!cabinet.picked() && !folder.closed;

  return (
    <View
      style={{
        position: "absolute",
        left: 0,
        right: 0,
        top: props.index ? ROW : 0,
        bottom: 0,
        translate: [0, level.lift],
        backgroundColor: folder.hue.sheet,
        boxShadow: props.index ? "0 -1px 0 0 #20222b1a, 0 -8px 16px -10px #20222b40" : undefined,
      }}
    >
      <View
        onDragOver={({ x }) => {
          over.set("head");
          if (covered()) hold.over(x);
        }}
        onDragLeave={leave}
        onDrop={cabinet.depth() >= props.index ? ({ value }) => drop(value) : undefined}
        style={{ height: ROW, backgroundColor: folder.hue.head }}
      >
        <Button
          ref={(view: ViewRef) => props.index > 0 && setTimeout(() => view.focus(), 0)}
          onPress={press}
          disabled={props.index === 0 && !covered()}
          accessibilityLabel={covered() ? `Back to ${folder.name}` : `Close ${folder.name}`}
          hoverStyle={{ backgroundColor: "#20222b0d" }}
          activeStyle={{ backgroundColor: "#20222b17" }}
          focusVisibleStyle={FOCUS}
          style={{
            height: ROW,
            flexDirection: "row",
            alignItems: "center",
            gap: 12,
            paddingLeft: 16,
            paddingRight: canFile() ? 104 : 16,
            boxShadow: over() === "head" ? `inset 0 0 0 2px ${folder.hue.icon}` : "none",
          }}
        >
          <Icon name={folder.icon} size={20} tint={folder.hue.icon} />
          <View style={{ flex: 1 }}>
            <Label strong>{folder.name}</Label>
          </View>
          <If
            when={over() === "head" && !folder.closed}
            else={
              <If when={covered() || (props.index > 0 && !canFile())}>
                <Icon name={covered() ? "chevron-up" : "chevron-down"} size={16} tint={MUTED} />
              </If>
            }
          >
            <Label small>{covered() ? "Hold to go back" : "Let go to file"}</Label>
          </If>
        </Button>
        <If when={canFile()}>
          <Button
            onPress={() => cabinet.file(cabinet.picked()!, folder)}
            accessibilityLabel={`File ${cabinet.picked()?.name} in ${folder.name}`}
            hoverStyle={{ backgroundColor: "#2149ad" }}
            activeStyle={{ scale: 0.97 }}
            focusVisibleStyle={{ outlineWidth: 2, outlineColor: BLUE, outlineOffset: 2 }}
            style={{
              position: "absolute",
              right: 10,
              top: 7,
              height: 32,
              paddingHorizontal: 12,
              borderRadius: 8,
              justifyContent: "center",
              backgroundColor: BLUE,
              transitionProperty: "colors, transform",
              transitionDuration: 130,
            }}
          >
            <Text style={{ fontSize: 13, lineHeight: 18, fontWeight: "500", color: "#ffffff" }}>File here</Text>
          </Button>
        </If>
      </View>

      <View
        onDragOver={() => over.set("body")}
        onDragLeave={leave}
        onDrop={front() ? ({ value, y }) => drop(value, y + scrolled) : undefined}
        accessibilityElementsHidden={covered()}
        style={{ flex: 1, boxShadow: over() === "body" && !folder.closed ? `inset 0 0 0 2px ${folder.hue.icon}` : "none" }}
      >
        <Scroll onScroll={(e) => (scrolled = e.offset.y)} style={{ flex: 1 }}>
          <View style={{ height: rows().length * ROW + 24 }}>
            <Each of={rows()} key={(row) => row.id}>
              {(row, i) => (
                <If
                  when={"folders" in row()}
                  else={<PaperRow cabinet={cabinet} paper={row() as Paper} row={i()} fresh={fresh(row() as Paper)} />}
                >
                  <FolderRow cabinet={cabinet} folder={row() as Folder} level={props.index} row={i()} scrolled={() => scrolled} />
                </If>
              )}
            </Each>
            <If when={!rows().length}>
              <View style={{ padding: 16 }}><Label muted>Nothing in here yet</Label></View>
            </If>
          </View>
        </Scroll>
      </View>

      <Each of={cabinet.levels().slice(props.index + 1, props.index + 2)} key={(next) => next.folder.id}>
        {(next) => <Sheet cabinet={cabinet} level={next()} index={props.index + 1} />}
      </Each>
    </View>
  );
}

// ---- The papers to file ----------------------------------------------------

function InboxRow(props: { cabinet: Cabinet; paper: Paper }) {
  const { cabinet } = props;
  const picked = () => cabinet.picked()?.id === props.paper.id;
  return (
    <View dragValue={props.paper} dragPreview={<Held paper={props.paper} />} class="data-dragging:opacity-40" style={{ cursor: "grab" }}>
      <Button
        accessibilityState={{ pressed: picked() }}
        onPress={() => cabinet.picked.set(picked() ? undefined : props.paper)}
        accessibilityLabel={`${props.paper.name}, from ${props.paper.from}`}
        hoverStyle={{ backgroundColor: picked() ? "#dbe4fb" : "#20222b0a" }}
        focusVisibleStyle={FOCUS}
        style={{
          height: 52,
          borderRadius: 10,
          flexDirection: "row",
          alignItems: "center",
          gap: 12,
          paddingHorizontal: 12,
          backgroundColor: picked() ? "#dbe4fb" : "#ffffff00",
        }}
      >
        <PaperMark />
        <View style={{ flex: 1 }}>
          <Label strong>{props.paper.name}</Label>
          <Label small muted>{props.paper.from}</Label>
        </View>
        <Label small muted>{props.paper.date}</Label>
      </Button>
    </View>
  );
}

// ---- The app ---------------------------------------------------------------

// Only to tell them apart, so one count does for all.
let ids = 0;
const paper = (name: string, from: string, date: string): Paper => ({ id: ids++, name, from, date });

const PLAIN: Hue = { icon: "#4a4f61", head: "#e3e5ed", sheet: "#fafafc" };
const CLAY: Hue = { icon: "#a14a31", head: "#f3ded7", sheet: "#fcf4f1" };
const TEAL: Hue = { icon: "#1f6f78", head: "#d3e8ea", sheet: "#f1f9f9" };
const PLUM: Hue = { icon: "#7d3f7c", head: "#ecdcec", sheet: "#faf4fa" };
const OCHRE: Hue = { icon: "#836010", head: "#f0e5c6", sheet: "#fbf8ed" };

const folder = (
  name: string,
  hue: Hue,
  folders: Folder[] = [],
  papers: Paper[] = [],
  icon: IconName = "folder",
  closed = false,
): Folder => ({ id: ids++, name, hue, folders, papers: signal(papers), icon, closed });
const years = (hue: Hue, name: string, from: string) =>
  [2026, 2025].map((year) =>
    folder(
      `${year}`,
      hue,
      [],
      ["Nov", "Aug", "May", "Feb"].map((month) => paper(`${name}, ${month} ${year}`, from, `${month} ${year}`)),
    ),
  );

// Made anew for every page: the folders hold what is filed.
const sampleCabinet = () =>
  folder(
    "Cabinet",
    PLAIN,
    [
      folder("Home", CLAY, [
        folder("Water", CLAY, years(CLAY, "Water bill", "Water company")),
        folder("Energy", CLAY, years(CLAY, "Energy bill", "Power company")),
        folder("Repairs", CLAY, [], [paper("Roof inspection", "Roofer", "Mar 2025")]),
        folder("Rent and contracts", CLAY, [], [paper("Lease, signed copy", "Landlord", "Jun 2024")]),
      ]),
      folder("Car", TEAL, [
        folder("Insurance", TEAL, [], [paper("Policy 2025", "Insurer", "Dec 2025")]),
        folder("Service", TEAL, [], [paper("Brakes and tyres", "Garage", "Oct 2025")]),
        folder("Parking and tolls", TEAL),
      ]),
      folder("Health", PLUM, [folder("Dentist", PLUM), folder("Optician", PLUM, [], [paper("Eye test", "Optician", "Sep 2025")])]),
      folder("Work", OCHRE, [folder("Payslips", OCHRE, years(OCHRE, "Payslip", "Employer")), folder("Expenses", OCHRE)]),
      folder(
        "Taxes 2024",
        PLAIN,
        [],
        [paper("Return, as filed", "Tax office", "Apr 2025"), paper("Receipt", "Tax office", "May 2025")],
        "lock",
        true,
      ),
    ],
    [],
    "layers",
  );

const INBOX = [
  paper("Water bill, December", "Water company", "Today"),
  paper("Car insurance renewal", "Insurer", "Today"),
  paper("Boiler service report and list of replaced parts", "Heating engineer", "Mon"),
  paper("Dentist invoice", "Dentist", "Mon"),
  paper("Payslip, December", "Employer", "Fri"),
];

function App() {
  setColorScheme("light");
  const inbox = signal(INBOX);
  const cabinet = createCabinet(sampleCabinet(), inbox);
  const wide = () => windowSize().width >= 760;
  const full = () => Math.min(400, windowSize().width - 32);

  const status = () => {
    const last = cabinet.last();
    if (cabinet.problem()) return cabinet.problem();
    if (last) return `${last.paper.name} is in ${cabinet.where(last.to)}`;
    return "Drag a paper onto a folder. Hold it there to look inside.";
  };

  return (
    <Scroll style={{ flex: 1, backgroundColor: "#eceef4" }}>
      <View style={{ minHeight: windowSize().height, alignItems: "center", justifyContent: "center", paddingVertical: 24 }}>
        <View style={{ flexDirection: wide() ? "row" : "column", gap: wide() ? 36 : 18 }}>
          <View style={{ width: wide() ? 330 : full(), gap: 10 }}>
            <View style={{ paddingHorizontal: 12, gap: 2 }}>
              <Text role="header" accessibilityLevel={1} style={{ fontSize: 22, lineHeight: 28, fontWeight: "600", color: INK }}>
                To file
              </Text>
              <Label muted>{inbox().length ? `${inbox().length} ${inbox().length === 1 ? "paper" : "papers"}` : "All filed"}</Label>
            </View>
            <Scroll style={{ height: wide() ? 300 : 234 }}>
              <Each of={inbox()} key={(p) => p.id}>{(p) => <InboxRow cabinet={cabinet} paper={p()} />}</Each>
            </Scroll>
          </View>

          <View style={{ width: wide() ? 420 : full(), gap: 10 }}>
            <View
              onKeyDown={(e) => {
                if (e.key === "Escape" && cabinet.depth() > 0) cabinet.shut(cabinet.depth() - 1);
              }}
              style={{
                height: wide() ? 470 : 390,
                borderRadius: 14,
                overflow: "hidden",
                backgroundColor: "#ffffff",
                boxShadow: "0 0 0 1px #20222b1a, 0 14px 30px -18px #20222b59",
              }}
            >
              <Sheet cabinet={cabinet} level={cabinet.levels()[0]!} index={0} />
            </View>
            <View style={{ minHeight: 36, flexDirection: "row", alignItems: "center", gap: 10, paddingHorizontal: 4 }}>
              <View style={{ flex: 1 }}>
                <Text style={{ fontSize: 13, lineHeight: 18, color: cabinet.problem() ? "#a02f22" : MUTED, numberOfLines: 2 }}>
                  {status()}
                </Text>
              </View>
              <If when={cabinet.last() && !cabinet.problem()}>
                <Button
                  onPress={cabinet.undo}
                  hitSlop={platform.desktop ? 0 : 6}
                  hoverStyle={{ backgroundColor: "#d5d9e5" }}
                  activeStyle={{ scale: 0.97 }}
                  focusVisibleStyle={FOCUS}
                  style={{ height: 32, paddingHorizontal: 12, borderRadius: 8, justifyContent: "center", backgroundColor: "#dfe2ec" }}
                >
                  <Text style={{ fontSize: 13, lineHeight: 18, fontWeight: "500", color: INK }}>Undo</Text>
                </Button>
              </If>
            </View>
          </View>
        </View>
      </View>
    </Scroll>
  );
}

mount(App);
