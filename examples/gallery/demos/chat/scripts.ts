// What the scripted assistant says. Its claims about NSH come from the
// guides on the project's site (`website/docs`): change them together.
import { type Feature } from "./timerCode";

export type StepState = "waiting" | "running" | "done" | "stopped";
export type StepId = "plan" | "write" | "run";

/** One thing a scripted reply does, in order. */
export type Beat =
  /** Thinks aloud: one quiet line, its text behind it. */
  | { think: string }
  /** Builds the next version of the focus timer, step by step. */
  | { build: Feature | null }
  /** Writes Markdown. */
  | { say: string }
  /** The connection drops: what was written stays, Retry goes on from there. */
  | { drop: string }
  /** The message waits this long for a connection first. */
  | { offline: number };

export type Scenario = {
  id: string;
  /** The words after the `/` of the command list. */
  command: string;
  /** What the command list says it does. */
  note: string;
  /** What the user "sends". */
  prompt: string;
  /** The conversation's title, once the reply starts. */
  title: string;
  beats: Beat[];
};

const list = `A list costs about as much with a million items as with thirty. Three things keep it that way:

1. **Only the rows near the screen exist.** Which rows those are is computed natively, not in your code.
2. **Cells are reused.** A row that scrolls far away gives its cell to another item, and only what reads \`item()\` changes.
3. **No JS while it moves.** Scrolling is the platform's own scroll view; your code only fills the cells it is asked for.

\`\`\`tsx
<List each={photos()} estimatedItemSize={76} style={{ flex: 1 }}>
  {(photo) => <PhotoRow photo={photo()} />}
</List>
\`\`\`

Because cells move between items, keep what belongs to an item, such as whether it is open or liked, in your data and not in a signal inside the row.`;

const reloadStart = `\`nsh run App.tsx\` builds the app, opens it and keeps watching your files. On each save:

1. The app is built again.
2. The build is pushed to every connected host, a window, a simulator or a phone, `;

const reloadRest = `and each one updates in place.
3. A build that fails shows its error over the app, with the line in your \`.tsx\` file.

For a device on your network, \`nsh dev App.tsx --server-only\` starts the server alone.`;

const motion = `Everything you would call an animation. You describe it once and the platform plays it, frame by frame, on the UI thread:

- **Transitions** ease a style from one value to the next.
- **Animated values** drive springs, drags, scroll-linked effects and drawings.
- **Layout animations** move what an update rearranged.

A busy app cannot make them stutter, and they cost none of your code while they run. The focus ring you can ask me for is one animated value.`;

export const scenarios: Scenario[] = [
  {
    id: "timer",
    command: "timer",
    note: "Build an app that runs in the reply",
    prompt: "Build me a focus timer",
    title: "Focus timer",
    beats: [
      { think: "A focus timer is one number counting down, a ring that shows it, and a way to start and stop. The ring can be a single animated value, so it moves without JS; a signal holds the seconds for the text." },
      { build: null },
      { say: "Here is your focus timer, running. Press **Start** and the ring empties natively; JS only counts the seconds.\n\nAsk for a change and it happens to the timer you see, without losing its time." },
    ],
  },
  {
    id: "list",
    command: "list",
    note: "Markdown with code to copy",
    prompt: "Why is an NSH list fast?",
    title: "Why lists are fast",
    beats: [{ think: "The question is about scrolling long data. What matters is how many rows exist, what happens to one that leaves the screen, and what runs while the finger moves." }, { say: list }],
  },
  {
    id: "reload",
    command: "retry",
    note: "A reply that loses its connection",
    prompt: "What happens when I save a file?",
    title: "Saving a file",
    beats: [{ say: reloadStart }, { drop: "The connection dropped before I finished." }, { say: reloadRest }],
  },
  {
    id: "motion",
    command: "offline",
    note: "A message that waits for the network",
    prompt: "What can I animate without JS?",
    title: "Animation without JS",
    beats: [{ offline: 2600 }, { say: motion }],
  },
];

export const scenario = (id: string) => scenarios.find((s) => s.id === id)!;

/** What each follow-up of the timer asks, does and says when it is done. */
export const followUps: Record<Feature, { prompt: string; plan: string; done: string; version: string }> = {
  break: {
    prompt: "Add a 5-minute break",
    plan: "A second mode with its own length",
    done: "The timer has a **Break** now. When a focus session ends it moves to five minutes of break, and back.",
    version: "5-minute break",
  },
  calm: {
    prompt: "Use a calmer color",
    plan: "One token, in the ring and the button",
    done: "The ring and the button are blue now. It is one theme token, `chart-2`, so it follows light and dark.",
    version: "Calmer color",
  },
  sessions: {
    prompt: "Show today's sessions",
    plan: "A count, and a dot for each of four",
    done: "Finished sessions fill the dots at the bottom, four to a day. Only a session you see through counts.",
    version: "Today's sessions",
  },
};

export const FEATURES = Object.keys(followUps) as Feature[];

const freeform = `I am a scripted demo, so I only know a few conversations, and yours is not one of them yet. These I know well:

- **Build me a focus timer**, then change it
- **Why is an NSH list fast?**
- **What can I animate without JS?**

Type \`/\` to see them all.`;

/** What `text` asks for: a follow-up of the running timer, a scenario, or neither. The network behaves: only the commands lose it. */
export function understand(text: string, features: readonly Feature[] | null): Scenario {
  const t = text.toLowerCase();
  if (features) {
    const wanted: Feature | null = /\b(break|rest|pause between)\b/.test(t) ? "break" : /colou?r|calm|blue/.test(t) ? "calm" : /session|today|count/.test(t) ? "sessions" : null;
    if (wanted && !features.includes(wanted)) {
      const f = followUps[wanted];
      return { id: `timer:${wanted}`, command: "", note: "", prompt: text, title: "Focus timer", beats: [{ build: wanted }, { say: f.done }] };
    }
    if (wanted) return { id: `timer:${wanted}`, command: "", note: "", prompt: text, title: "Focus timer", beats: [{ say: "The timer already does that. Pick an earlier version under it to go back to one that does not." }] };
  }
  if (/timer|pomodoro/.test(t)) return scenario("timer");
  if (/\blists?\b|scroll/.test(t)) return scenario("list");
  if (/animat|motion/.test(t)) return { ...scenario("motion"), beats: [{ say: motion }] };
  if (/\bsave|reload|dev server/.test(t)) return { ...scenario("reload"), beats: [{ say: reloadStart + reloadRest }] };
  return { id: "freeform", command: "", note: "", prompt: text, title: "", beats: [{ say: freeform }] };
}

/** A title from the message's own words, until the reply names the conversation. */
export function titleOf(text: string): string {
  const line = text.trim().split("\n")[0];
  if (line.length <= 40) return line;
  return `${line.slice(0, 40).replace(/\s+\S*$/, "")}…`;
}
