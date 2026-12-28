/** `nsh/web`: the page around an app on the web. */
import type { JSX } from "nsh:types";

/** One `<meta>` of the page: `name` (`"robots"`, `"twitter:card"`) or `property`
 * (Open Graph's `"og:image"`) with its `content`. */
export interface HeadMeta {
  name?: string;
  property?: string;
  content: string;
}

/** What a `<Head>` sets in the page's `<head>`; what it leaves out is the
 * `<Head>`s' mounted before it. */
export interface HeadProps {
  /** The document's title (`<title>`, and `og:title` unless `meta` sets one). */
  title?: string;
  /** The page's summary (`<meta name="description">`, and `og:description`). */
  description?: string;
  /** The page's canonical URL, or a path of the site (`"/notes/q3"`, from
   * the directory the site is published to): `<link rel="canonical">`. */
  canonical?: string;
  /** The page's language (`<html lang>`): `"en"`, `"zh-CN"`. */
  lang?: string;
  /** More `<meta>`s: Open Graph, Twitter cards, `robots`. */
  meta?: HeadMeta[];
  /** Structured data (schema.org), as a JSON-LD `<script>`. */
  jsonLd?: object;
}

/** The page's `<head>` while it is mounted: its title, description, canonical
 * URL, language, metadata and structured data. It renders nothing; the native
 * hosts, which this runs in, have no page and ignore it. */
export function Head(props: HeadProps): JSX.Element {
  return null;
}
