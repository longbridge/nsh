// What the scripted assistant says. Its claims about NSH come from the
// guides on the project's site (`website/docs`): change them together.
import { platform } from "nsh";
import { photoUrl } from "../../../nsh-gallery-ui/photos";
import { at, type CardKind, COLD, DAY, FOCUS, spell, total, WET } from "./cards";
import { type Feature } from "./timerCode";

export type StepState = "waiting" | "running" | "done" | "stopped";
export type StepId = "plan" | "write" | "run" | "search" | "read";

/** One thing a scripted reply does, in order. */
export type Beat =
  /** Thinks aloud: one quiet line, its text behind it. */
  | { think: string }
  /** Builds the next version of the focus timer, step by step. */
  | { build: Feature | null }
  /** Puts a live card in the reply. */
  | { show: CardKind }
  /** Searches the documentation: the pages come in one by one. */
  | { search: string }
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
  /** A photo that goes with the prompt. */
  attachment?: { image: string; name: string; size: string };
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

1. The app is built again, and only the modules that changed are sent.
2. A phone, a browser or a terminal takes them in place at once. A desktop window waits: it shows `;

const reloadRest = `**Update ready · Reload**, so a save never interrupts what you are doing in the app.
3. A build that fails shows its error over the app at once. The last build that worked goes on running.

Prefer it without the question? Run with \`--auto-reload\`.`;

const computedValue = `When a signal it read changes, and only then. In between it keeps its result, however often you read it.

\`\`\`tsx
const price = signal(12);
const quantity = signal(2);
const total = computed(() => price() * quantity());
\`\`\`

Set \`price\` and \`total\` is worked out again. Set anything it does not read and it is not.`;

const motion = `Everything you would call an animation. You describe it once and the platform plays it, frame by frame:

- **Transitions** ease a style from one value to the next.
- **Animated values** drive springs, drags, scroll-linked effects and drawings.
- **Layout animations** move what an update rearranged.

${platform.os === "web"
    ? "Play the two dots: a signal moves the second one, frame by frame. In an app on a phone or a desktop the first goes on while your code is busy, and only the second waits."
    : "Play the two dots, then keep the code busy. The one that a signal moves waits for your code; the other does not notice."}`;

const warmest = DAY.reduce((a, b) => (b.temp > a.temp ? b : a));
const wettest = DAY.reduce((a, b) => (b.rain > a.rain ? b : a));
const weather = `**Yes, take one.** On this sample day it is still ${warmest.temp}°C at ${at(warmest.hour)}, but ${DAY[wettest.hour].temp}° by ${at(wettest.hour)}, when rain is most likely at ${wettest.rain}%.

Drag the time to see another hour. I say jacket below ${COLD}°C or from a ${WET}% chance of rain.`;

/** Numbers that stay with their units where a line ends. */
const kept = (minutes: number) => spell(minutes).replace(/ /g, "\u00a0");
const best = FOCUS.this.indexOf(Math.max(...FOCUS.this));
const LONG = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"];
const more = total("this") - total("last");
const plot = `You focused for **${kept(total("this"))}**, ${kept(Math.abs(more))} ${more > 0 ? "more" : "less"} than the week before. ${LONG[best]} was the longest day, with ${kept(FOCUS.this[best])}.

The numbers are made up, the chart is not: point at a day, or compare the weeks.`;

const search = `Four things, from the documentation:

- **Use a list.** It costs about the same with a million items as with thirty.[1]
- **Keep the row light.** Its code runs each time a cell changes items.[2]
- **Tie looks to the scroll natively.** Fade a header with \`scrollValue\`, not \`onScroll\`.[3]
- **Animate with animated values,** so a busy moment in your code does not show.[4]`;

const photo = `A rocket has just gone up at night, and the camera kept its shutter open for the whole climb. What you see as one bright arc is the path of its flame.

In front stands a booster on its four legs, in the light of a lamp on the left. On the right, a trailer and a few parked trucks give you its size.`;

const puzzle = `The ball costs **$0.05**.

The answer that comes first is ten cents. But then the bat is $1.10, and the two make $1.20. Move the price down until they fit.`;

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
    note: "Ten thousand rows to scroll",
    prompt: "Why is an NSH list fast?",
    title: "Why lists are fast",
    beats: [{ think: "The question is about scrolling long data. What matters is how many rows exist, what happens to one that leaves the screen, and what runs while the finger moves. A list to scroll shows it better than words." }, { show: "rows" }, { say: list }],
  },
  {
    id: "plot",
    command: "plot",
    note: "A chart that answers the pointer",
    prompt: "Plot a week of focus time",
    title: "A week of focus",
    beats: [{ show: "plot" }, { say: plot }],
  },
  {
    id: "docs",
    command: "docs",
    note: "An answer with its sources",
    prompt: "Search the docs: how do I keep scrolling smooth?",
    title: "Smooth scrolling",
    beats: [{ search: "smooth scrolling" }, { say: search }],
  },
  {
    id: "photo",
    command: "photo",
    note: "A photo to point into",
    prompt: "What is in this photo?",
    title: "A launch at night",
    attachment: { image: photoUrl("booster", "360x360"), name: "launch-at-night.jpg", size: "33 KB" },
    beats: [{ show: "photo" }, { say: photo }],
  },
  {
    id: "weather",
    command: "weather",
    note: "A day, hour by hour",
    prompt: "Do I need a jacket in Lisbon tonight?",
    title: "A jacket in Lisbon",
    beats: [{ show: "weather" }, { say: weather }],
  },
  {
    id: "think",
    command: "think",
    note: "Thinks before it answers",
    prompt: "A bat and a ball cost $1.10. The bat costs $1 more than the ball. What does the ball cost?",
    title: "The bat and the ball",
    beats: [
      { think: "Ten cents comes to mind first. Check it: then the bat is $1.10 and the two make $1.20. That is ten cents too much, so no. Call the ball x. The bat is x + 1.00, and together 2x + 1.00 = 1.10. So 2x is 0.10 and x is 0.05. Check again: 0.05 + 1.05 = 1.10, and 1.05 is exactly 1.00 more than 0.05. Five cents it is." },
      { show: "puzzle" },
      { say: puzzle },
    ],
  },
  {
    id: "motion",
    command: "motion",
    note: "Animation while the code is busy",
    prompt: "What can I animate without JS?",
    title: "Animation without JS",
    beats: [{ show: "motion" }, { say: motion }],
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
    id: "computed",
    command: "offline",
    note: "A message that waits for the network",
    prompt: "When does a computed value run again?",
    title: "Computed values",
    beats: [{ offline: 2600 }, { say: computedValue }],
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

const known = `- **Build me a focus timer**, then change it
- **Plot a week of focus time**
- **Why is an NSH list fast?**
- **What is in this photo?**

Type \`/\` to see them all.`;
const freeform = `I am a scripted demo, so I only know a few conversations, and yours is not one of them yet. These I know well:

${known}`;
const unseen = `I am a scripted demo, so I cannot open what you attached. It has not left your device. These I know well:

${known}`;

/** What `text` asks for: a follow-up of the running timer, a scenario, or neither. The network behaves: only the commands lose it. */
export function understand(text: string, features: readonly Feature[] | null, attached = false): Scenario {
  const other = (say: string): Scenario => ({ id: "freeform", command: "", note: "", prompt: text, title: "", beats: [{ say }] });
  // Its answers are about its own photo, never about one of the user's.
  if (attached) return other(unseen);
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
  if (/\bplot|chart|graph/.test(t)) return scenario("plot");
  if (/\bdocs?\b|documentation/.test(t)) return scenario("docs");
  if (/photo|picture/.test(t)) return scenario("photo");
  if (/weather|jacket|lisbon/.test(t)) return scenario("weather");
  if (/\bbat\b.*\bball\b/.test(t)) return scenario("think");
  if (/\blists?\b|scroll/.test(t)) return scenario("list");
  if (/animat|motion/.test(t)) return scenario("motion");
  if (/computed/.test(t)) return { ...scenario("computed"), beats: [{ say: computedValue }] };
  if (/\bsave|reload|dev server/.test(t)) return { ...scenario("reload"), beats: [{ say: reloadStart + reloadRest }] };
  return other(freeform);
}

/** A title from the message's own words, until the reply names the conversation. */
export function titleOf(text: string): string {
  const line = text.trim().split("\n")[0];
  if (line.length <= 40) return line;
  return `${line.slice(0, 40).replace(/\s+\S*$/, "")}…`;
}
