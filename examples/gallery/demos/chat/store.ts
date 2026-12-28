// The conversations and the replies being written in them. A conversation
// keeps its messages, draft, place and running reply itself, so leaving one
// changes nothing in it: the reply goes on, and the sidebar says so.
import { batch, cleanup, computed, platform, type Signal, signal, untracked } from "nsh";
import { play as sound } from "../../../nsh-gallery-ui/sound";
import { type Card, createCard } from "./cards";
import { presets } from "./history";
import { type Failure, localReply, type Provider } from "./local";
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
  /** What to play again (Regenerate), and the beats left after a dropped connection (Retry). */
  scenario: Scenario;
  rest?: Beat[];
  model: Model;
  thought?: { text: string; seconds: number; open: boolean };
  steps: Step[];
  /** The live card it put in the reply. */
  card?: Card;
  /** The version of the timer it built. */
  version?: number;
  md: string;
  status: Status;
  error?: Failure;
  measured?: Measured;
  rating?: "up" | "down";
};
export type Msg = User | Assistant;

/** A version of the timer: what it can do, and the lines that made it. */
export type Version = { number: number; name: string; features: Feature[]; code: string; added: number[] };

/** The app a conversation built. */
export type Artifact = {
  timer: Timer;
  versions: Signal<Version[]>;
  /** The number of the version running now. */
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
  stopped: boolean;
  thought: Signal<string>;
  /** Set once the thought is finished. */
  thoughtFor: Signal<number | null>;
  steps: Signal<Step[]>;
  md: Signal<string>;
  /** What the status line says it is doing. */
  doing: Signal<string>;
  seconds: Signal<number>;
  cancel?: () => void;
};

export type Conversation = {
  id: string;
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
  queue: Signal<{ id: string; text: string }[]>;
  offline: Signal<boolean>;
  artifact: Signal<Artifact | null>;
};

/** Thrown into a reply that was stopped. */
class Stopped extends Error {}

const HOUR = 3_600_000;
/** Characters a second, about as fast as an eye can follow. */
const PROSE = 210;
const CODE = 900;

const frame = () => new Promise<void>((resolve) => requestAnimationFrame(() => resolve()));
const sleep = (ms: number) => new Promise<void>((resolve) => setTimeout(resolve, ms));
const words = (text: string) => text.split(/\s+/).filter(Boolean).length;

export type Store = ReturnType<typeof createStore>;

export function createStore() {
  let ids = 0;
  /** The demo is gone: nothing goes on. */
  let closed = false;
  const nextId = () => `m${ids++}`;
  /** Messages that come in with a motion, once, whichever row shows them. */
  const arriving = new Set<string>();

  const make = (title: string, at: number, messages: Msg[] = []): Conversation => ({
    id: nextId(),
    title: signal(title),
    pinned: signal(false),
    at: signal(at),
    messages: signal(messages),
    draft: signal(""),
    attachment: signal<Attachment | null>(null),
    place: { row: null },
    run: signal<Run | null>(null),
    unread: signal(false),
    queue: signal<{ id: string; text: string }[]>([]),
    offline: signal(false),
    artifact: signal<Artifact | null>(null),
  });

  /** What a scenario of an old conversation said and showed, all of it there already. */
  const scene = (s: Scenario): Msg[] => {
    const show = s.beats.find((b): b is { show: Card["kind"] } => "show" in b);
    const md = s.beats.flatMap((b) => ("say" in b ? [b.say] : [])).join("");
    return [
      { kind: "user", id: nextId(), text: s.prompt, attachment: s.attachment },
      { kind: "assistant", id: nextId(), scenario: s, model: "NSH", steps: [], card: show && createCard(show.show, false), md, status: "done" },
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
          : { kind: "assistant", id: nextId(), scenario: { id: "past", command: "", note: "", prompt: p.turns[i - 1], title: p.title, beats: [{ say: text }] }, model: "NSH", steps: [], md: text, status: "done" },
      ),
    );

  /** Every conversation with something in it. */
  const all = signal<Conversation[]>(presets.map(past));
  /** The one on screen; a new one joins `all` with its first message. */
  const current = signal<Conversation>(make("New chat", Date.now()));
  const empty = computed(() => current().messages().length === 0);
  /** The mascot of the empty state is on its way to the first reply, whose own mark waits for it. */
  const flying = signal(false);
  const model = signal<Model>("NSH");
  /** Local CLIs answer on a native desktop only, and only when chosen. */
  const local = platform.desktop && platform.os !== "web";

  const open = (c: Conversation) => {
    batch(() => {
      current.set(c);
      c.unread.set(false);
    });
  };
  /** A fresh conversation; the empty one on screen stays. */
  const create = () => {
    if (!untracked(empty)) open(make("New chat", Date.now()));
  };

  const setMessage = (c: Conversation, id: string, change: (m: Assistant) => Assistant) =>
    c.messages.update((list) => list.map((m) => (m.id === id && m.kind === "assistant" ? change(m) : m)));

  // --- Writing a reply ----------------------------------------------------

  const reply = async (c: Conversation, s: Scenario, o: { at?: string; beats?: Beat[]; md?: string } = {}) => {
    const by = untracked(model);
    const run: Run = {
      id: o.at ?? nextId(),
      stopped: false,
      thought: signal(""),
      thoughtFor: signal<number | null>(null),
      steps: signal<Step[]>([]),
      md: signal(o.md ?? ""),
      doing: signal("Thinking"),
      seconds: signal(0),
    };
    const began = performance.now();
    let lines: number | undefined;
    let version: number | undefined;
    const seconds = () => Math.max(1, Math.round((performance.now() - began) / 1000));
    const ticker = setInterval(() => run.seconds.set(Math.floor((performance.now() - began) / 1000)), 1000);
    const wait = async (ms: number) => {
      await sleep(ms);
      if (run.stopped) throw new Stopped();
    };
    /** Lets `text` out at `rate` characters a second, a few with each frame. */
    const type = async (length: number, rate: number, show: (count: number) => void) => {
      const from = performance.now();
      for (let count = 0; count < length; ) {
        await frame();
        if (run.stopped) throw new Stopped();
        const due = Math.min(length, Math.floor(((performance.now() - from) * rate) / 1000));
        if (due > count) {
          count = due;
          batch(() => show(due));
        }
      }
    };
    /** Freezes the reply into its message. */
    const end = (status: Exclude<Status, "writing">, error?: Failure, rest?: Beat[]) => {
      clearInterval(ticker);
      run.cancel = undefined;
      const md = run.md();
      batch(() => {
        setMessage(c, run.id, (m) => ({
          ...m,
          status,
          error,
          rest,
          md,
          version: version ?? m.version,
          thought: run.thought() ? { text: run.thought(), seconds: run.thoughtFor() ?? seconds(), open: false } : m.thought,
          steps: run.steps().length ? run.steps().map((step) => (step.state === "done" ? step : { ...step, state: "stopped" })) : m.steps,
          measured: status === "error" ? undefined : { words: words(md), seconds: seconds(), lines },
        }));
        c.artifact()?.writing.set(null);
        if (c.artifact()?.versions().length === 0) c.artifact.set(null);
        c.run.set(null);
        c.at.set(Date.now());
        if (untracked(current) !== c) c.unread.set(true);
      });
      if (status === "done") sound("ready", { volume: 0.35 });
      const [next, ...later] = untracked(c.queue);
      if (next && status !== "error") {
        c.queue.set(later);
        say(c, next.text);
      }
    };

    batch(() => {
      if (o.at) setMessage(c, o.at, (m) => ({ ...m, status: "writing", error: undefined, measured: undefined, md: o.md ?? "", ...(o.md ? {} : { thought: undefined, rating: undefined }) }));
      else {
        arriving.add(run.id);
        c.messages.update((list) => [...list, { kind: "assistant", id: run.id, scenario: s, model: by, steps: [], md: "", status: "writing" }]);
      }
      c.run.set(run);
    });

    if (by !== "NSH") {
      run.doing.set(`Asking ${by}`);
      const turns = untracked(c.messages).filter((m) => m.id !== run.id);
      const prompt =
        "You are a helpful chat assistant. Answer the final user message using the conversation below. Reply directly in Markdown. Do not use tools or modify files.\n\n" +
        turns.map((m) => (m.kind === "user" ? `User: ${m.text}` : `Assistant: ${m.md}`)).join("\n\n");
      try {
        const kill = localReply(
          by,
          prompt,
          (chunk) => {
            if (run.stopped) return;
            run.doing.set("Writing");
            batch(() => run.md.update((md) => md + chunk));
          },
          (failure) => !run.stopped && end(failure ? "error" : "done", failure),
        );
        // A local CLI has no beat to stop at: it ends here.
        run.cancel = () => {
          kill();
          end("stopped");
        };
      } catch (error) {
        const detail = error instanceof Error ? error.message : String(error);
        end("error", { text: `The ${by.toLowerCase()} CLI could not be started.`, detail });
      }
      return;
    }

    const step = (id: StepId, change: Partial<Step>) => batch(() => run.steps.update((list) => list.map((x) => (x.id === id ? { ...x, ...change } : x))));

    /** Plans, writes and runs the next version of the timer. */
    const build = async (feature: Feature | null) => {
      const before = c.artifact();
      const latest = before?.versions().at(-1);
      const features = feature && latest ? [...latest.features, feature] : [];
      const ops = changes(latest?.code ?? "", timerCode(features));
      /** The lines this version adds, or the whole source of the first one. */
      const count = feature ? ops.filter((op) => op.kind === "add").length : timerCode(features).split("\n").length;
      run.steps.set([
        { id: "plan", state: "running", title: feature ? "Plan the change" : "Plan the timer", note: feature ? followUps[feature].plan : "Seconds in a signal, a native ring" },
        { id: "write", state: "waiting", title: feature ? "Edit FocusTimer.tsx" : "Write FocusTimer.tsx", note: "" },
        { id: "run", state: "waiting", title: "Run it", note: "" },
      ]);
      run.doing.set(feature ? "Planning the change" : "Planning the timer");
      await wait(1100);

      const artifact: Artifact = before ?? {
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
        artifact.shown.set(version!);
        artifact.writing.set(null);
        artifact.tab.set("preview");
        step("run", { state: "done", note: feature ? "The same timer, its time kept" : "25 minutes, ready to start" });
        setMessage(c, run.id, (m) => ({ ...m, version }));
        run.doing.set("Writing");
      });
      await wait(420);
    };

    /** Finds the pages one after another, then reads them. */
    const look = async (what: string) => {
      const card = createCard("docs", true) as Extract<Card, { kind: "docs" }>;
      run.steps.set([
        { id: "search", state: "running", title: "Search the documentation", note: `“${what}”` },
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
        step("search", { state: "done", note: `${DOCS.length} pages` });
        step("read", { state: "running" });
        run.doing.set("Reading the pages");
      });
      await wait(1100);
      step("read", { state: "done" });
      await wait(260);
    };

    try {
      // The first reply waits for the mascot to reach it.
      await wait(untracked(flying) ? 640 : o.beats ? 500 : 420);
      const beats = o.beats ?? s.beats;
      for (let i = 0; i < beats.length; i++) {
        const beat = beats[i];
        if ("think" in beat) {
          const from = performance.now();
          await type(beat.think.length, PROSE * 0.75, (n) => run.thought.set(beat.think.slice(0, n)));
          run.thoughtFor.set(Math.max(1, Math.round((performance.now() - from) / 1000)));
          await wait(260);
        } else if ("build" in beat) await build(beat.build);
        else if ("search" in beat) await look(beat.search);
        else if ("show" in beat) {
          run.doing.set("Making something to use");
          setMessage(c, run.id, (m) => ({ ...m, card: createCard(beat.show, true) }));
          await wait(700);
        } else if ("say" in beat) {
          run.doing.set("Writing");
          const before = run.md();
          await type(beat.say.length, PROSE, (n) => run.md.set(before + beat.say.slice(0, n)));
        } else if ("drop" in beat) {
          run.doing.set("Waiting for the network");
          await wait(1200);
          end("error", { text: beat.drop, detail: "Simulated: this conversation always loses its connection here once. Retry goes on from the last word." }, beats.slice(i + 1));
          return;
        }
      }
      end("done");
    } catch (e) {
      if (!(e instanceof Stopped)) throw e;
      end("stopped");
    }
  };

  // --- What the user does -------------------------------------------------

  /** Sends `text` in `c`: at once, or after the reply being written. */
  const say = (c: Conversation, text: string, attachment?: Attachment, played?: Scenario) => {
    if (closed) return;
    if (untracked(c.run) || untracked(c.offline)) {
      if (text) c.queue.update((q) => [...q, { id: nextId(), text }]);
      return;
    }
    const artifact = untracked(c.artifact);
    const s = played ?? understand(text, artifact ? untracked(artifact.versions).at(-1)?.features ?? [] : null, !!attachment);
    const wait = untracked(model) === "NSH" ? s.beats.find((b): b is { offline: number } => "offline" in b) : undefined;
    const user: User = { kind: "user", id: nextId(), text, attachment: attachment ?? (untracked(model) === "NSH" ? s.attachment : undefined), waiting: !!wait };
    arriving.add(user.id);
    sound("tap");
    const first = untracked(c.messages).length === 0;
    batch(() => {
      if (first) {
        c.title.set(titleOf(text || attachment?.name || "New chat"));
        all.update((list) => [c, ...list]);
      }
      c.messages.update((list) => [...list, user]);
      c.at.set(Date.now());
      c.place.row = null;
      c.offline.set(!!wait);
    });
    const answer = () => {
      if (closed) return;
      void reply(c, { ...s, beats: s.beats.filter((b) => !("offline" in b)) });
      // The conversation takes its name once the reply is under way.
      if (first && s.title) setTimeout(() => untracked(c.title) === titleOf(text) && c.title.set(s.title), 900);
    };
    if (!wait) return answer();
    setTimeout(() => {
      batch(() => {
        c.offline.set(false);
        c.messages.update((list) => list.map((m) => (m.id === user.id ? { ...user, waiting: false } : m)));
      });
      answer();
    }, wait.offline);
  };

  const send = () => {
    const c = untracked(current);
    const text = c.draft().trim();
    const attachment = c.attachment();
    if (!text && !attachment) return;
    batch(() => {
      c.draft.set("");
      if (!c.run()) c.attachment.set(null);
    });
    say(c, text, attachment ?? undefined);
  };

  const stop = (c = untracked(current)) => {
    const run = untracked(c.run);
    if (!run) return;
    run.stopped = true;
    run.cancel?.();
  };

  /** Goes on after a dropped connection, or asks the CLI again. */
  const retry = (m: Assistant) => {
    const c = untracked(current);
    if (untracked(c.run)) return;
    void reply(c, m.scenario, m.rest ? { at: m.id, beats: m.rest, md: m.md } : { at: m.id });
  };
  const regenerate = (m: Assistant) => {
    const c = untracked(current);
    if (untracked(c.run)) return;
    void reply(c, { ...m.scenario }, { at: m.id, beats: m.scenario.beats.filter((b) => !("drop" in b || "offline" in b || "build" in b || "search" in b || "show" in b)) });
  };

  /** Makes an earlier version the newest one. */
  const restore = (a: Artifact, from: Version) => {
    const number = a.versions().at(-1)!.number + 1;
    const added = applied(changes(a.versions().at(-1)!.code, from.code), Infinity).added;
    batch(() => {
      a.versions.update((list) => [...list, { ...from, number, name: `${from.name}, restored`, added }]);
      a.shown.set(number);
    });
  };

  /** Takes a conversation out; the function given back puts it where it was. */
  const remove = (c: Conversation) => {
    const at = untracked(all).indexOf(c);
    const shown = untracked(current) === c;
    stop(c);
    batch(() => {
      all.update((list) => list.filter((x) => x !== c));
      if (shown) create();
    });
    return () => {
      all.update((list) => [...list.slice(0, at), c, ...list.slice(at)]);
      if (shown) open(c);
    };
  };

  cleanup(() => {
    closed = true;
    for (const c of new Set([...untracked(all), untracked(current)])) {
      stop(c);
      untracked(c.artifact)?.timer.dispose();
    }
  });

  return {
    all,
    current,
    empty,
    model,
    local,
    arriving,
    flying,
    open,
    create,
    say,
    send,
    stop,
    retry,
    regenerate,
    restore,
    remove,
    setMessage: (id: string, change: (m: Assistant) => Assistant) => setMessage(untracked(current), id, change),
    unqueue: (id: string) => untracked(current).queue.update((q) => q.filter((x) => x.id !== id)),
    /** The follow-ups of the timer still to ask for. */
    followUps: () => {
      const latest = current().artifact()?.versions().at(-1);
      return latest ? FEATURES.filter((f) => !latest.features.includes(f)).map((f) => followUps[f].prompt) : [];
    },
    play: (id: string) => say(untracked(current), scenario(id).prompt, undefined, scenario(id)),
  };
}
