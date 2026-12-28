import { cleanup, List, type ListRef, signal, Text, View } from "nsh";
import { Button, colors, focusRing, hovered, terminal, TERMINAL_ROW } from "../../../ui";
import { alpha } from "../../../ui";
import type { RowsCard } from "../cards";
import { Swap } from "../controls";
import { Frame } from "./Frame";

const COUNT = 10_000;
const ROW = terminal ? TERMINAL_ROW : 40;
const items = Array.from({ length: COUNT }, (_, i) => i + 1);
const grouped = (n: number) => String(n).replace(/\B(?=(\d{3})+(?!\d))/g, ",");

/** Ten thousand rows and a count of those that exist: each cell counts itself in as it is made and out as it goes. */
export function Rows(props: { card: RowsCard }) {
  const { card } = props;
  const cells = signal(0);
  let list: ListRef | undefined;
  const cell = () => {
    cells.update((n) => n + 1);
    cleanup(() => cells.update((n) => n - 1));
  };
  const like = (row: number) =>
    card.liked.update((set) => {
      const next = new Set(set);
      if (!next.delete(row)) next.add(row);
      return next;
    });
  return (
    <Frame title={`${grouped(COUNT)} rows`} note="Scroll them. Mark some, go away and come back." fresh={card.fresh} aside={
      <View style={{ alignItems: "flex-end" }}>
        <Text testID="cells" style={{ fontSize: 20, lineHeight: 24, fontWeight: "600", color: colors.accent, fontVariant: ["tabular-nums"] }}>{cells()}</Text>
        <Text style={{ fontSize: 12, lineHeight: 16, color: colors.muted }}>exist right now</Text>
      </View>
    }>
      <View style={{ height: 5 * ROW + ROW / 2, borderTopWidth: terminal ? 0 : 1, borderBottomWidth: terminal ? 0 : 1, borderColor: colors.line, marginHorizontal: terminal ? 0 : -16 }}>
        <List ref={list} testID="rows" each={items} keyExtractor={(n) => String(n)} estimatedItemSize={ROW} keyboardShouldPersistTaps="handled" style={{ flex: 1 }}>
          {(item) => {
            cell();
            const on = () => card.liked().has(item());
            return (
              <View
                onPress={() => like(item())}
                role="checkbox"
                accessibilityLabel={`Row ${grouped(item())}`}
                accessibilityState={{ checked: on() }}
                hoverStyle={hovered()}
                activeStyle={{ backgroundColor: alpha(colors.text, 0.08) }}
                focusVisibleStyle={focusRing(-3)}
                style={{ height: ROW, flexDirection: "row", alignItems: "center", gap: 12, paddingHorizontal: terminal ? 0 : 16 }}
              >
                <Text style={{ flex: 1, fontSize: 14, color: on() ? colors.text : colors.muted, fontVariant: ["tabular-nums"] }}>Row {grouped(item())}</Text>
                <If when={!terminal} else={<Text style={{ color: colors.accent }}>{on() ? "✓" : "○"}</Text>}>
                  <Swap icon={on() ? { lucide: "circle-check" } : { glyph: "circle" }} size={17} tint={on() ? colors.accent : colors.faint} lively />
                </If>
              </View>
            );
          }}
        </List>
      </View>
      <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
        <Button label="First" accessibilityLabel="Go to the first row" size="small" variant="secondary" onPress={() => list?.scrollToIndex({ index: 0, animated: false })} />
        <Button label="Middle" accessibilityLabel="Go to the middle row" size="small" variant="secondary" onPress={() => list?.scrollToIndex({ index: COUNT / 2 - 1, animated: false })} />
        <Button label="Last" accessibilityLabel="Go to the last row" size="small" variant="secondary" onPress={() => list?.scrollToEnd({ animated: false })} />
        <Text style={{ flex: 1, fontSize: 12, color: colors.muted, textAlign: "right", fontVariant: ["tabular-nums"] }}>{card.liked().size ? `${card.liked().size} marked` : ""}</Text>
      </View>
    </Frame>
  );
}
