// The live cards of the replies: what each one holds. The state is kept with
// the message, not in its views, so a card is as it was left after its row
// was scrolled away or another conversation was open.
import { type Signal, signal } from "nsh";
import { DOCS } from "./sources";

export type CardKind = "plot" | "rows" | "weather" | "motion" | "puzzle" | "docs" | "photo";

type Base<K extends CardKind> = { kind: K; id: number; /** It has not been on screen yet: what it plays as it comes in, it plays once. */ fresh: boolean };

export type PlotCard = Base<"plot"> & { week: Signal<"this" | "last">; mark: Signal<"bars" | "line"> };
export type RowsCard = Base<"rows"> & { liked: Signal<ReadonlySet<number>> };
export type WeatherCard = Base<"weather"> & { unit: Signal<"C" | "F">; /** The hour picked to go out. */ hour: Signal<number> };
export type MotionCard = Base<"motion">;
export type PuzzleCard = Base<"puzzle"> & { /** What the ball costs, in cents. */ ball: Signal<number> };
export type DocsCard = Base<"docs"> & { /** How many results have come in. */ found: Signal<number>; state: Signal<"searching" | "done" | "stopped">; open: Signal<number | null> };
export type PhotoCard = Base<"photo"> & { spot: Signal<number | null> };
export type Card = PlotCard | RowsCard | WeatherCard | MotionCard | PuzzleCard | DocsCard | PhotoCard;

let ids = 0;

/** A card as a reply first shows it (`fresh`), or as one of an old conversation. */
export function createCard(kind: CardKind, fresh: boolean): Card {
  const base = { id: ids++, fresh };
  switch (kind) {
    case "plot":
      return { ...base, kind, week: signal<"this" | "last">("this"), mark: signal<"bars" | "line">("bars") };
    case "rows":
      return { ...base, kind, liked: signal<ReadonlySet<number>>(new Set()) };
    case "weather":
      return { ...base, kind, unit: signal<"C" | "F">("C"), hour: signal(20) };
    case "motion":
      return { ...base, kind };
    case "puzzle":
      return { ...base, kind, ball: signal(10) };
    case "docs":
      return { ...base, kind, found: signal(fresh ? 0 : DOCS.length), state: signal<"searching" | "done" | "stopped">(fresh ? "searching" : "done"), open: signal<number | null>(null) };
    case "photo":
      return { ...base, kind, spot: signal<number | null>(null) };
  }
}

// --- What the cards show ----------------------------------------------------

/** Minutes of focus a day, made up. */
export const DAYS = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
export const FOCUS = { this: [50, 75, 100, 25, 125, 50, 0], last: [75, 50, 25, 75, 50, 25, 25] };
export const total = (week: keyof typeof FOCUS) => FOCUS[week].reduce((a, b) => a + b, 0);
/** "1 h 15 min" of 75. */
export const spell = (minutes: number) => [Math.floor(minutes / 60) && `${Math.floor(minutes / 60)} h`, (minutes % 60 || !minutes) && `${minutes % 60} min`].filter(Boolean).join(" ");

/** An autumn day, made up: the degrees Celsius and the chance of rain, in percent, of each hour. */
export const DAY = [15, 14, 14, 13, 13, 13, 14, 15, 17, 18, 20, 21, 22, 23, 23, 22, 21, 20, 18, 17, 16, 15, 15, 14].map((temp, hour) => ({
  hour,
  temp,
  rain: [5, 5, 5, 5, 10, 10, 10, 5, 5, 0, 0, 0, 5, 5, 10, 15, 25, 35, 50, 65, 70, 60, 40, 25][hour],
}));
/** The rule the reply gives: below this it is cold, from this chance on it is wet. */
export const COLD = 18;
export const WET = 40;
export const jacket = (hour: number) => DAY[hour].temp < COLD || DAY[hour].rain >= WET;
export const at = (hour: number) => `${String(hour).padStart(2, "0")}:00`;

/** What is in the photo, and where, in shares of its width and height. */
export const SPOTS = [
  { name: "Light trail", x: 0.195, y: 0.165, w: 0.515, h: 0.755, says: "One rocket's climb, drawn by its own flame. It rises, passes the clouds and bends away until it is a thread." },
  { name: "Clouds", x: 0.1, y: 0.02, w: 0.5, h: 0.46, says: "Lit orange from inside where the trail goes through them, and smeared by the wind while the shutter was open." },
  { name: "Booster", x: 0.482, y: 0.31, w: 0.05, h: 0.62, says: "Another rocket's first stage, back on the ground: dark at the top, sooty down its side." },
  { name: "Legs", x: 0.385, y: 0.69, w: 0.22, h: 0.25, says: "Folded out, they hold the booster up. They would lie flat along its side in flight." },
  { name: "Floodlight", x: 0.075, y: 0.7, w: 0.115, h: 0.25, says: "A lamp on a mast on a trailer, bright enough to turn into a star. It lights the ground and the booster." },
] as const;
