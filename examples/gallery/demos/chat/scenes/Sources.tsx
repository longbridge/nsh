import { openUrl, platform, reduceMotion, Text, View, type ViewRef } from "nsh";
import { HoverCard } from "nsh/base";
import { alpha, Button, colors, focusRing, hovered, popupSurface, terminal, TERMINAL_COLUMN } from "../../../ui";
import type { DocsCard } from "../cards";
import { Rise, slide } from "../controls";
import { Glyph } from "../glyphs";
import { DOCS, type Source } from "../sources";
import { Frame } from "./Frame";

function Number(props: { n: number }) {
  return (
    <View style={{ width: terminal ? 2 * TERMINAL_COLUMN : 20, height: 20, borderRadius: 6, alignItems: "center", justifyContent: "center", backgroundColor: terminal ? undefined : alpha(colors.text, 0.07) }}>
      <Text style={{ fontSize: 11, fontWeight: "600", color: colors.muted, fontVariant: ["tabular-nums"] }}>{props.n}</Text>
    </View>
  );
}

/** The pages found, as they come in; a press shows what each says. */
export function Sources(props: { card: DocsCard }) {
  const { card } = props;
  let root: ViewRef | undefined;
  const note = () => {
    if (card.state() === "searching") return "Searching";
    if (card.state() === "stopped" && card.found() < DOCS.length) return card.found() ? `Stopped after ${card.found()} of ${DOCS.length} pages` : "Stopped before the first page";
    return `${DOCS.length} pages. The search is scripted, the pages are real.`;
  };
  const row = (source: Source, i: number) => {
    const open = () => card.open() === i;
    return (
      <Rise still={!card.fresh} style={{ borderTopWidth: i && !terminal ? 1 : 0, borderTopColor: colors.line }}>
        <View
          onPress={() => {
            if (!reduceMotion() && !terminal) root?.animateLayout(slide(240));
            card.open.set(open() ? null : i);
          }}
          role="button"
          accessibilityLabel={`Source ${i + 1}: ${source.title}`}
          accessibilityState={{ expanded: open() }}
          hoverStyle={hovered()}
          activeStyle={{ backgroundColor: alpha(colors.text, 0.08) }}
          focusVisibleStyle={focusRing(-3)}
          style={{ minHeight: terminal ? undefined : 44, flexDirection: "row", alignItems: "center", gap: 12, paddingHorizontal: terminal ? 0 : 16 }}
        >
          <Number n={i + 1} />
          <Text style={{ fontSize: 14, fontWeight: "500", color: colors.text }}>{source.title}</Text>
          <Text style={{ flex: 1, numberOfLines: 1, fontSize: 13, color: colors.muted }}>{source.section}</Text>
          <If when={!terminal}>
            <View style={{ transform: [{ rotate: open() ? "180deg" : "0deg" }], transitionProperty: "transform", transitionDuration: 200, transitionTimingFunction: "ease-out" }}>
              <Glyph name="caret-down" size={14} tint={colors.faint} />
            </View>
          </If>
        </View>
        <If when={open()}>
          <Rise from={-4} style={{ paddingStart: terminal ? 2 * TERMINAL_COLUMN : 48, paddingEnd: 16, paddingBottom: terminal ? 0 : 14, gap: terminal ? 0 : 10, alignItems: "flex-start" }}>
            <Text style={{ userSelect: "text", fontSize: 14, lineHeight: 21, color: colors.muted }}>“{source.quote}”</Text>
            <Button label="Open the page" size="small" variant="secondary" onPress={() => void openUrl(source.url)} />
          </Rise>
        </If>
      </Rise>
    );
  };
  return (
    <Frame title="NSH documentation" note={note()} fresh={card.fresh}>
      <View ref={root} style={{ marginHorizontal: terminal ? 0 : -16, marginBottom: terminal ? 0 : -16, borderTopWidth: terminal ? 0 : 1, borderTopColor: colors.line, minHeight: terminal || card.state() === "stopped" ? undefined : DOCS.length * 45 }}>
        <Each of={DOCS.slice(0, card.found())} key={(s) => s.url}>
          {(source, i) => row(source(), i())}
        </Each>
      </View>
    </Frame>
  );
}

/**
 * A number in the text: its source shows under the pointer, and a press opens
 * the page. A finger has no pointer to rest, so its tap shows the source
 * instead; the keyboard and a screen reader (`clickCount` 0) open it anywhere.
 */
export function Citation(props: { n: number }) {
  const source = DOCS[props.n - 1];
  if (!source || terminal) return <Text style={{ color: colors.muted }}>[{props.n}]</Text>;
  return (
    <HoverCard
      offset={6}
      margin={8}
      openDelay={250}
      popupClass="transition-opacity duration-150 ease-in motion-reduce:transition-none"
      popupEndingClass="opacity-0"
      popupStyle={{ ...popupSurface(), padding: 0 }}
      trigger={
        <View
          onPress={(e) => (platform.desktop || e.clickCount === 0) && void openUrl(source.url)}
          role="link"
          accessibilityLabel={`Source ${props.n}, ${source.title}`}
          hoverStyle={{ backgroundColor: alpha(colors.accent, 0.2) }}
          focusVisibleStyle={focusRing(1)}
          hitSlop={8}
          style={{ height: 16, minWidth: 16, marginHorizontal: 2, paddingHorizontal: 4, borderRadius: 5, alignItems: "center", justifyContent: "center", backgroundColor: alpha(colors.text, 0.08), transitionProperty: "background-color", transitionDuration: 120 }}
        >
          <Text style={{ fontSize: 10.5, lineHeight: 14, fontWeight: "600", color: colors.muted }}>{props.n}</Text>
        </View>
      }
    >
      <View style={{ width: 280, padding: 14, gap: 8, alignItems: "flex-start" }}>
        <Text style={{ fontSize: 13, fontWeight: "600", color: colors.text }}>{source.title}</Text>
        <Text style={{ fontSize: 13, lineHeight: 19, color: colors.muted }}>“{source.quote}”</Text>
        <Button label="Open the page" size="small" variant="secondary" onPress={() => void openUrl(source.url)} />
      </View>
    </HoverCard>
  );
}
