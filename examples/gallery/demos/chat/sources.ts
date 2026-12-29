// The pages of the project's site the "search" finds, each with a sentence of
// it word for word: change them together with `website/docs`.

export type Source = { title: string; section: string; quote: string; url: string };

export const DOCS: Source[] = [
  {
    title: "Lists",
    section: "Long and endless lists",
    quote: "A list of a million items costs about as much as a list of thirty.",
    url: "https://nsh.dev/docs/lists/",
  },
  {
    title: "Performance",
    section: "Virtualize long lists",
    quote: "Keep rows cheap: a row binds once per recycle, so its code runs while the user scrolls.",
    url: "https://nsh.dev/docs/performance/#6-virtualize-long-lists",
  },
  {
    title: "Scrolling",
    section: "Scroll events",
    quote: "For something that only has to look scroll-linked, such as a header that fades or a parallax image, use scrollValue instead: it runs entirely natively.",
    url: "https://nsh.dev/docs/scrolling/#scroll-events",
  },
  {
    title: "Animation",
    section: "What runs where",
    quote: "Anything that can be an animated value should be one.",
    url: "https://nsh.dev/docs/animation/#what-runs-where",
  },
];
