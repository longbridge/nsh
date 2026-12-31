// The conversations and the replies being written in them. A conversation
// keeps its messages, draft, place and running reply itself, so leaving one
// changes nothing in it: the reply goes on, and the sidebar says so. What goes
// on by itself (a reply, a wait, a CLI) belongs to a scope, and stopping it,
// deleting the conversation and leaving the demo all end that scope.
import { batch, cleanup, computed, platform, type Signal, signal, untracked } from "nsh";
import { play as sound } from "../../../nsh-gallery-ui/sound";
import { type Card, createCard } from "./cards";
import { presets } from "./history";
import { type Ask, type Failure, localReply, notStarted, type Provider } from "./local";
import { createScope, type Scope, Stopped } from "./scope";
import { type Beat, FEATURES, followUps, type Scenario, scenario, type StepId, type StepState, titleOf, understand } from "./scripts";
import { DOCS } from "./sources";
import { createTimer, type Timer } from "./timer";
import { applied, changes, type Feature, timerCode } from "./timerCode";

export type Model = "NSH" | Provider;
export type Attachment = { image?: string; name: string; size: string };
export type Step = { id: StepId; state: StepState; title: string; note: string };
export type Status = "writing" | "done" | "stopped" | "error";

/** What a finished reply measured of itself. */
export type Measured = { words: number; seconds: number; /** Lines of code it wrote or changed. */ lines?: number };

export type User = { kind: "user"; id: string; text: string; attachment?: Attachment; waiting?: boolean };
export type Assistant = {
  kind: "assistant";
  id: string;
  /** What to play again. */
  scenario: Scenario;
  /** The beats whose card or version it has: written again, it keeps them and makes only what is missing. */
  made: Beat[];
  /** The beats left after a dropped connection: Retry goes on with them. */
  rest?: Beat[];
  /** The milliseconds it took so far, for a retry that goes on. */
  spent?: number;
  model: Model;
  thought?: { text: string; seconds: number; open: boolean };
  steps: Step[];
  /** The live card it put in the reply. */
  card?: Card;
  /** The version of the timer it built. */
  version?: number;
  md: string;
  status: Status;
  error?: Failure & { /** What was said about it shows. */ open?: boolean };
  measured?: Measured;
  rating?: "up" | "down";
};
export type Msg = User | Assistant;

/** What the user sends: as it was written, or a scenario played by its command. */
export type Outgoing = { text: string; attachment?: Attachment; played?: Scenario };

/** A version of the timer: what it can do, and the lines that made it. */
export type Version = { number: number; name: string; features: Feature[]; code: string; added: number[] };

/** The app a conversation built. */
export type Artifact = {
  id: string;
  timer: Timer;
  versions: Signal<Version[]>;
  /** The number of the version running now; `show` changes it. */
  shown: Signal<number>;
  /** The source as it is being written, `null` while none is. */
  writing: Signal<{ code: string; added: number[] } | null>;
  /** Whether it is open beside the conversation (or over it, where there is no room beside). */
  open: Signal<boolean>;
  tab: Signal<"preview" | "code">;
};

/** A reply being written. Its text and steps live here until it ends, so a word costs its own text and not the list. */
export type Run = {
  id: string;
  /** What it waits for, its clock and its CLI. */
  scope: Scope;
  /** Freezes the reply into its message and ends its scope; the first one counts. */
  settle: (status: Exclude<Status, "writing">, error?: Failure, rest?: Beat[]) => void;
  thought: Signal<string>;
  /** Set once the thought is finished. */
  thoughtFor: Signal<number | null>;
  steps: Signal<Step[]>;
  md: Signal<string>;
  /** What the status line says it is doing. */
  doing: Signal<string>;
  seconds: Signal<number>;
};

export type Conversation = {
  id: string;
  /** `false` once it is deleted or the demo is gone: nothing is sent or answered in it. */
  live: boolean;
  /** Its timers, but for those of a reply. */
  scope: Scope;
  title: Signal<string>;
  pinned: Signal<boolean>;
  /** When its last message came, in milliseconds since 1970. */
  at: Signal<number>;
  messages: Signal<Msg[]>;
  draft: Signal<string>;
  attachment: Signal<Attachment | null>;
  /** Where the reader left it: `null` at its end. */
  place: { row: { index: number; offset: number } | null };
  run: Signal<Run | null>;
  unread: Signal<boolean>;
  queue: Signal<(Outgoing & { id: string })[]>;
  offline: Signal<boolean>;
  /** What happens when the connection is back, and in how long. */
  connect: { ms: number; run: () => void } | null;
  artifact: Signal<Artifact | null>;
};

const HOUR = 3_600_000;
/** Characters a second, about as fast as an eye can follow. */
const PROSE = 210;
const CODE = 900;

const words = (text: string) => text.split(/\s+/).filter(Boolean).length;

/** The conversation up to the reply asked for, as a CLI gets it. It reads no attachment, and is told so. */
const promptOf = (turns: Msg[]) =>
  "You are a helpful chat assistant. Answer the final user message using the conversation below. Reply directly in Markdown. Do not use tools or modify files.\n\n" +
  turns
    .flatMap((m) => {
      if (m.kind === "assistant") return m.md ? [`Assistant: ${m.md}`] : [];
      const note = m.attachment && `[The user attached "${m.attachment.name}". You only have its name and cannot open it: say so if the answer depends on it.]`;
      return [`User: ${[m.text, note].filter(Boolean).join("\n")}`];
    })
    .join("\n\n");

/** Lets go of a picked photo's bytes. */
const release = (a: Attachment | null | undefined) => {
  if (a?.image?.startsWith("blob:")) URL.revokeObjectURL(a.image);
};

export type Store = ReturnType<typeof createStore>;

/** `ask` runs a local CLI. */
export function createStore(ask: Ask = localReply) {
  let ids = 0;
  const nextId = () => `m${ids++}`;
  /** Messages that come in with a motion, once, whichever row shows them. */
  const arriving = new Set<string>();
  /** Replies written before the reader's eyes, while their row shows them: what joins them at their end comes in with a motion. */
  const watched = new Set<string>();

  const make = (title: string, at: number, messages: Msg[] = []): Conversation => ({
    id: nextId(),
    live: true,
    scope: createScope(),
    title: signal(title),
    pinned: signal(false),
    at: signal(at),
    messages: signal(messages),
    draft: signal(""),
    attachment: signal<Attachment | null>(null),
    place: { row: null },
    run: signal<Run | null>(null),
    unread: signal(false),
    queue: signal<(Outgoing & { id: string })[]>([]),
    offline: signal(false),
    connect: null,
    artifact: signal<Artifact | null>(null),
  });

  /** What a scenario of an old conversation said and showed, all of it there already. */
  const scene = (s: Scenario): Msg[] => {
    const show = s.beats.find((b): b is { show: Card["kind"] } => "show" in b);
    const md = s.beats.flatMap((b) => ("say" in b ? [b.say] : [])).join("");
    return [
      { kind: "user", id: nextId(), text: s.prompt, attachment: s.attachment },
      { kind: "assistant", id: nextId(), scenario: s, model: "NSH", steps: [], made: show ? [show] : [], card: show && createCard(show.show, false), md, status: "done" },
    ];
  };
  const past = (p: (typeof presets)[number]) =>
    "scene" in p ? make(p.title, Date.now() - p.hours * HOUR, scene(scenario(p.scene))) :
    make(
      p.title,
      Date.now() - p.hours * HOUR,
      p.turns.map((text, i): Msg =>
        i % 2 === 0
          ? { kind: "user", id: nextId(), text }
          : { kind: "assistant", id: nextId(), scenario: { id: "past", command: "", note: "", prompt: p.turns[i - 1], title: p.title, beats: [{ say: text }] }, model: "NSH", steps: [], made: [], md: text, status: "done" },
      ),
    );

  /** Every conversation with something in it. */
  const all = signal<Conversation[]>(presets.map(past));
  /** The one nothing was sent in yet, with what is typed and attached there; it joins `all` with its first message. */
  let fresh: Conversation | null = make("New chat", Date.now());
  /** The one on screen. */
  const current = signal<Conversation>(fresh);
  /** The one deleted last, and where it was, while it can be had back: one for every sidebar there is. */
  const deleted = signal<{ c: Conversation; at: number; shown: boolean } | null>(null);
  let expires: number | undefined;
  const empty = computed(() => current().messages().length === 0);
  /** The mascot of the empty state is on its way to the first reply, whose own mark waits for it. */
  const flying = signal(false);
  const model = signal<Model>("NSH");
  /** Local CLIs answer on a native desktop only, and only when chosen. */
  const local = platform.desktop && platform.os !== "web";

  const open = (c: Conversation) =>
    batch(() => {
      current.set(c);
      c.unread.set(false);
    });
  /** The conversation to start in, as it was left. */
  const create = () => open((fresh ??= make("New chat", Date.now())));

  /** Whether a reply can begin in `c`. Everything that begins one asks here, so there is never a second. */
  const free = (c: Conversation) => c.live && !c.run() && !c.offline();

  const setMessage = (c: Conversation, id: string, change: (m: Assistant) => Assistant) =>
    c.messages.update((list) => list.map((m) => (m.id === id && m.kind === "assistant" ? change(m) : m)));

  // --- Writing a reply ----------------------------------------------------

  /** Has the assistant answer in `c`: anew, or `again` a message it wrote, from its start or going on where it was cut off. */
  const reply = async (c: Conversation, s: Scenario, again?: { m: Assistant; goOn: boolean }) => {
    const by = untracked(model);
    const old = again?.m;
    // The cards go with what the script says; a version is part of the timer, whoever writes about it.
    const made = (old?.made ?? []).filter((b) => by === "NSH" || "build" in b);
    const has = untracked(() => untracked(c.artifact)?.versions().at(-1)?.features ?? []);
    const beats = again?.goOn ? old!.rest! : s.beats.filter((b) => !("offline" in b) && !(old && "drop" in b) && !made.includes(b) && !("build" in b && b.build && has.includes(b.build)));
    const spent = again?.goOn ? (old!.spent ?? 0) : 0;
    const began = performance.now() - spent;
    const seconds = () => Math.max(1, Math.round((performance.now() - began) / 1000));
    const scope = createScope();
    let lines: number | undefined;
    let version: number | undefined;
    const run: Run = {
      id: old?.id ?? nextId(),
      scope,
      settle: (status, error, rest) => {
        if (scope.over) return;
        scope.end();
        const md = run.md();
        batch(() => {
          setMessage(c, run.id, (m) => {
            if (m.card?.kind === "docs" && m.card.state() === "searching") m.card.state.set("stopped");
            return {
              ...m,
              status,
              error,
              rest,
              md,
              made,
              spent: performance.now() - began,
              version: version ?? m.version,
              thought: run.thought() ? { text: run.thought(), seconds: run.thoughtFor() ?? seconds(), open: false } : m.thought,
              steps: run.steps().length ? run.steps().map((step) => (step.state === "done" ? step : { ...step, state: "stopped" })) : m.steps,
              measured: status === "error" ? undefined : { words: words(md), seconds: seconds(), lines },
            };
          });
          c.artifact()?.writing.set(null);
          if (c.artifact()?.versions().length === 0) c.artifact.set(null);
          c.run.set(null);
          if (!c.live) return;
          c.at.set(Date.now());
          if (untracked(current) !== c) c.unread.set(true);
        });
        if (status === "done") sound("ready", { volume: 0.35 });
        if (status !== "error") next(c);
      },
      thought: signal(""),
      thoughtFor: signal<number | null>(null),
      steps: signal<Step[]>([]),
      md: signal(again?.goOn ? old!.md : ""),
      doing: signal("Thinking"),
      seconds: signal(Math.floor(spent / 1000)),
    };
    scope.every(1000, () => run.seconds.set(Math.floor((performance.now() - began) / 1000)));
    const { wait } = scope;
    /** Lets `text` out at `rate` characters a second, a few with each frame. */
    const type = async (length: number, rate: number, show: (count: number) => void) => {
      const from = performance.now();
      for (let count = 0; count < length; ) {
        await scope.frame();
        const due = Math.min(length, Math.floor(((performance.now() - from) * rate) / 1000));
        if (due > count) {
          count = due;
          batch(() => show(due));
        }
      }
    };

    batch(() => {
      if (!old) {
        arriving.add(run.id);
        c.messages.update((list) => [...list, { kind: "assistant", id: run.id, scenario: s, model: by, steps: [], made: [], md: "", status: "writing" }]);
      } else
        setMessage(c, old.id, (m) => ({
          ...m,
          status: "writing",
          error: undefined,
          measured: undefined,
          ...(again.goOn ? {} : {
            model: by,
            md: "",
            thought: undefined,
            rating: undefined,
            // What was cut off half made is made anew.
            card: made.some((b) => "show" in b || "search" in b) ? m.card : undefined,
            steps: made.some((b) => "build" in b || "search" in b) ? m.steps : [],
          }),
        }));
      c.run.set(run);
    });

    if (by !== "NSH") {
      run.doing.set(`Asking ${by}`);
      const messages = untracked(c.messages);
      const turns = messages.slice(0, messages.findIndex((m) => m.id === run.id));
      try {
        scope.hold(
          ask(
            by,
            promptOf(turns),
            (chunk) => {
              if (scope.over) return;
              run.doing.set("Writing");
              batch(() => run.md.update((md) => md + chunk));
            },
            (failure) => run.settle(failure ? "error" : "done", failure),
          ),
        );
      } catch (error) {
        run.settle("error", notStarted(by, error));
      }
      return;
    }

    const step = (id: StepId, change: Partial<Step>) => batch(() => run.steps.update((list) => list.map((x) => (x.id === id ? { ...x, ...change } : x))));

    /** Plans, writes and runs the next version of the timer. */
    const build = async (beat: Extract<Beat, { build: unknown }>) => {
      const feature = beat.build;
      run.steps.set([
        { id: "plan", state: "running", title: feature ? "Plan the change" : "Plan the timer", note: feature ? followUps[feature].plan : "Seconds in a signal, a native ring" },
        { id: "write", state: "waiting", title: feature ? "Edit FocusTimer.tsx" : "Write FocusTimer.tsx", note: "" },
        { id: "run", state: "waiting", title: "Run it", note: "" },
      ]);
      run.doing.set(feature ? "Planning the change" : "Planning the timer");
      await wait(1100);

      // Only now: an earlier version can be restored while it plans. Nothing is while it writes.
      const before = c.artifact();
      const latest = before?.versions().at(-1);
      const features = feature && latest ? [...latest.features, feature] : [];
      const ops = changes(latest?.code ?? "", timerCode(features));
      /** The lines this version adds, or the whole source of the first one. */
      const count = feature ? ops.filter((op) => op.kind === "add").length : timerCode(features).split("\n").length;
      const artifact: Artifact = before ?? {
        id: nextId(),
        timer: createTimer(() => artifact.versions().find((v) => v.number === artifact.shown())?.features ?? []),
        versions: signal<Version[]>([]),
        shown: signal(0),
        writing: signal<{ code: string; added: number[] } | null>(null),
        open: signal(true),
        tab: signal<"preview" | "code">("code"),
      };
      batch(() => {
        step("plan", { state: "done" });
        step("write", { state: "running" });
        run.doing.set(feature ? "Editing FocusTimer.tsx" : "Writing FocusTimer.tsx");
        artifact.writing.set(applied(ops, 0));
        artifact.tab.set("code");
        if (!before) c.artifact.set(artifact);
      });
      if (feature) {
        // An edit goes from change to change, not from the first line down.
        for (let i = 0; i < ops.length; i++) {
          if (ops[i].kind === "keep" || (i + 1 < ops.length && ops[i + 1].kind !== "keep")) continue;
          await wait(260);
          const next = applied(ops, i + 1);
          batch(() => {
            artifact.writing.set(next);
            step("write", { note: `${next.added.length} of ${count} lines` });
          });
        }
        await wait(300);
      } else {
        const code = timerCode(features);
        let shown = 0;
        await type(code.length, CODE, (length) => {
          const written = code.slice(0, length);
          artifact.writing.set({ code: written, added: [] });
          const now = written.split("\n").length;
          if (now !== shown) step("write", { note: `${(shown = now)} lines` });
        });
      }
      batch(() => {
        step("write", { state: "done", note: `${count} ${count === 1 ? "line" : "lines"}${feature ? " changed" : ""}` });
        step("run", { state: "running" });
        run.doing.set("Running it");
        // The version before is in view when the change reaches it.
        if (feature) artifact.tab.set("preview");
      });
      await wait(700);
      const done = applied(ops, ops.length);
      lines = count;
      version = (latest?.number ?? 0) + 1;
      batch(() => {
        artifact.versions.update((list) => [...list, { number: version!, name: feature ? followUps[feature].version : "First version", features, code: done.code, added: feature ? done.added : [] }]);
        show(artifact, version!);
        made.push(beat);
        artifact.writing.set(null);
        artifact.tab.set("preview");
        step("run", { state: "done", note: feature ? "The same timer, its time kept" : "25 minutes, ready to start" });
        setMessage(c, run.id, (m) => ({ ...m, version }));
        run.doing.set("Writing");
      });
      await wait(420);
    };

    /** Finds the pages one after another, then reads them. */
    const look = async (beat: Extract<Beat, { search: unknown }>) => {
      const card = createCard("docs", true) as Extract<Card, { kind: "docs" }>;
      run.steps.set([
        { id: "search", state: "running", title: "Search the documentation", note: `“${beat.search}”` },
        { id: "read", state: "waiting", title: "Read the pages", note: "" },
      ]);
      run.doing.set("Searching the documentation");
      await wait(700);
      setMessage(c, run.id, (m) => ({ ...m, card }));
      for (let i = 1; i <= DOCS.length; i++) {
        await wait(320);
        batch(() => card.found.set(i));
      }
      batch(() => {
        card.state.set("done");
        step("search", { state: "done", note: `${DOCS.length} pages` });
        step("read", { state: "running" });
        run.doing.set("Reading the pages");
      });
      await wait(1100);
      step("read", { state: "done" });
      made.push(beat);
      await wait(260);
    };

    try {
      // The first reply waits for the mascot to reach it.
      await wait(untracked(flying) ? 640 : old ? 500 : 420);
      for (let i = 0; i < beats.length; i++) {
        const beat = beats[i];
        if ("think" in beat) {
          const from = performance.now();
          await type(beat.think.length, PROSE * 0.75, (n) => run.thought.set(beat.think.slice(0, n)));
          run.thoughtFor.set(Math.max(1, Math.round((performance.now() - from) / 1000)));
          await wait(260);
        } else if ("build" in beat) await build(beat);
        else if ("search" in beat) await look(beat);
        else if ("show" in beat) {
          run.doing.set("Making something to use");
          setMessage(c, run.id, (m) => ({ ...m, card: createCard(beat.show, true) }));
          made.push(beat);
          await wait(700);
        } else if ("say" in beat) {
          run.doing.set("Writing");
          const before = run.md();
          await type(beat.say.length, PROSE, (n) => run.md.set(before + beat.say.slice(0, n)));
        } else if ("drop" in beat) {
          run.doing.set("Waiting for the network");
          await wait(1200);
          run.settle("error", { text: beat.drop, detail: "Simulated: this conversation always loses its connection here once. Retry goes on from the last word." }, beats.slice(i + 1));
          return;
        }
      }
      run.settle("done");
    } catch (e) {
      // Whoever stopped it has settled it.
      if (!(e instanceof Stopped)) throw e;
    }
  };

  // --- What the user does -------------------------------------------------

  /** Sends `out` in `c`: at once, or after the reply being written. */
  const say = (c: Conversation, out: Outgoing) => {
    const { text, attachment, played } = out;
    if (!c.live || (!text && !attachment)) return;
    if (!untracked(() => free(c))) {
      c.queue.update((q) => [...q, { ...out, id: nextId() }]);
      return;
    }
    const artifact = untracked(c.artifact);
    const s = played ?? understand(text, artifact ? untracked(artifact.versions).at(-1)?.features ?? [] : null, !!attachment);
    const scripted = untracked(model) === "NSH";
    const wait = scripted ? s.beats.find((b): b is { offline: number } => "offline" in b) : undefined;
    const user: User = { kind: "user", id: nextId(), text, attachment: attachment ?? (scripted ? s.attachment : undefined), waiting: !!wait };
    arriving.add(user.id);
    sound("tap");
    const first = untracked(c.messages).length === 0;
    if (first && c === fresh) fresh = null;
    batch(() => {
      if (first) {
        c.title.set(titleOf(text || attachment?.name || "New chat"));
        all.update((list) => [c, ...list]);
      }
      c.messages.update((list) => [...list, user]);
      c.at.set(Date.now());
      c.place.row = null;
    });
    const answer = () => {
      void reply(c, s);
      // The conversation takes its name once the reply is under way.
      if (first && s.title) c.scope.after(900, () => untracked(c.title) === titleOf(text) && c.title.set(s.title));
    };
    if (!wait) return answer();
    c.connect = {
      ms: wait.offline,
      run: () => {
        c.connect = null;
        batch(() => {
          c.offline.set(false);
          c.messages.update((list) => list.map((m) => (m.id === user.id ? { ...user, waiting: false } : m)));
        });
        answer();
      },
    };
    reconnect(c);
  };
  const reconnect = (c: Conversation) => {
    c.offline.set(true);
    c.scope.after(c.connect!.ms, () => c.connect?.run());
  };

  /** Sends what waits for its turn. */
  const next = (c: Conversation) => {
    if (!untracked(() => free(c))) return;
    const [out, ...later] = untracked(c.queue);
    if (!out) return;
    c.queue.set(later);
    say(c, out);
  };

  const send = () => {
    const c = untracked(current);
    const out: Outgoing = { text: c.draft().trim(), attachment: c.attachment() ?? undefined };
    if (!out.text && !out.attachment) return;
    batch(() => {
      c.draft.set("");
      c.attachment.set(null);
    });
    say(c, out);
  };

  /** Puts a picked file in the composer of `c`, or takes it out. */
  const attach = (c: Conversation, a: Attachment | null) => {
    // The conversation can be gone by the time a file is picked.
    if (!c.live) return release(a);
    release(untracked(c.attachment));
    c.attachment.set(a);
  };

  const stop = () => untracked(untracked(current).run)?.settle("stopped");

  /** Goes on after a dropped connection; another model, or a CLI, starts over. */
  const retry = (m: Assistant) => {
    const c = untracked(current);
    if (untracked(() => free(c))) void reply(c, m.scenario, { m, goOn: !!m.rest && untracked(model) === m.model });
  };
  const regenerate = (m: Assistant) => {
    const c = untracked(current);
    if (untracked(() => free(c))) void reply(c, m.scenario, { m, goOn: false });
  };

  /** Runs version `number` of the app. */
  const show = (a: Artifact, number: number) =>
    batch(() => {
      a.shown.set(number);
      a.timer.fit();
    });

  /** Makes an earlier version the newest one. */
  const restore = (a: Artifact, from: Version) => {
    const number = a.versions().at(-1)!.number + 1;
    const added = applied(changes(a.versions().at(-1)!.code, from.code), Infinity).added;
    batch(() => {
      a.versions.update((list) => [...list, { ...from, number, name: `${from.name.replace(/, restored$/, "")}, restored`, added }]);
      show(a, number);
    });
  };

  /** Ends everything that goes on in `c`. */
  const halt = (c: Conversation) => {
    c.live = false;
    untracked(c.run)?.settle("stopped");
    c.scope.end();
    untracked(c.artifact)?.timer.pause();
  };
  /** `halt` for good. */
  const dispose = (c: Conversation) => {
    halt(c);
    release(untracked(c.attachment));
    for (const q of untracked(c.queue)) release(q.attachment);
    for (const m of untracked(c.messages)) if (m.kind === "user") release(m.attachment);
  };

  /** Lets go of the deleted one: the time to take it back is over. */
  const forget = () => {
    clearTimeout(expires);
    const gone = untracked(deleted);
    if (!gone) return;
    deleted.set(null);
    dispose(gone.c);
  };
  /** Takes a conversation out. For eight seconds `undo` puts it back where it was. */
  const remove = (c: Conversation) => {
    forget();
    halt(c);
    const shown = untracked(current) === c;
    batch(() => {
      deleted.set({ c, at: untracked(all).indexOf(c), shown });
      all.update((list) => list.filter((x) => x !== c));
      if (shown) create();
    });
    expires = setTimeout(forget, 8000);
  };
  const undo = () => {
    clearTimeout(expires);
    const back = untracked(deleted);
    if (!back) return;
    const { c, at, shown } = back;
    c.live = true;
    c.scope = createScope();
    batch(() => {
      deleted.set(null);
      all.update((list) => [...list.slice(0, at), c, ...list.slice(at)]);
      if (shown) open(c);
    });
    // What still waited goes on waiting.
    if (c.connect) reconnect(c);
    else next(c);
  };

  cleanup(() => {
    forget();
    if (fresh) dispose(fresh);
    untracked(all).forEach(dispose);
  });

  return {
    all,
    current,
    empty,
    model,
    local,
    arriving,
    watched,
    flying,
    open,
    create,
    say,
    send,
    stop,
    retry,
    regenerate,
    restore,
    show,
    attach,
    deleted,
    remove,
    undo,
    free,
    setMessage: (id: string, change: (m: Assistant) => Assistant) => setMessage(untracked(current), id, change),
    unqueue: (id: string) =>
      untracked(current).queue.update((q) => {
        release(q.find((x) => x.id === id)?.attachment);
        return q.filter((x) => x.id !== id);
      }),
    /** The follow-ups of the timer still to ask for. */
    followUps: () => {
      const latest = current().artifact()?.versions().at(-1);
      return latest ? FEATURES.filter((f) => !latest.features.includes(f)).map((f) => followUps[f].prompt) : [];
    },
    play: (id: string) => say(untracked(current), { text: scenario(id).prompt, played: scenario(id) }),
  };
}
