import { Text, View } from "nsh";
import { Slider } from "nsh/base";
import { alpha, colors } from "../../../ui";
import { sliderFill, sliderLook } from "../../../../nsh-gallery-ui/slider";
import type { PuzzleCard } from "../cards";
import { Swap } from "../controls";
import { Frame } from "./Frame";

const TOTAL = 110;
const money = (cents: number) => `$${(cents / 100).toFixed(2)}`;

/** The riddle to try by hand: set the ball's price, the bat's follows, and see whether the two make the total. */
export function Prices(props: { card: PuzzleCard }) {
  const { card } = props;
  const bat = () => card.ball() + 100;
  const sum = () => card.ball() + bat();
  const off = () => sum() - TOTAL;
  const line = (name: string, value: () => string) => (
    <View style={{ flexDirection: "row", alignItems: "baseline", justifyContent: "space-between" }}>
      <Text style={{ fontSize: 14, color: colors.muted }}>{name}</Text>
      <Text style={{ fontSize: 14, color: colors.text, fontVariant: ["tabular-nums"] }}>{value()}</Text>
    </View>
  );
  return (
    <Frame title="Try a price" note="The bat always costs $1.00 more" fresh={card.fresh}>
      <View style={{ flexDirection: "row", alignItems: "center", gap: 12 }}>
        <Text style={{ width: 28, fontSize: 14, color: colors.muted }}>Ball</Text>
        <Slider value={card.ball()} min={1} max={20} step={1} accessibilityLabel="The ball's price" accessibilityValue={{ text: money(card.ball()) }} onChange={({ value }) => card.ball.set(value as number)} rangeStyle={sliderFill(0, (card.ball() - 1) / 19)} {...sliderLook()} style={{ flex: 1 }} />
        <Text style={{ width: 44, fontSize: 14, color: colors.text, textAlign: "right", fontVariant: ["tabular-nums"] }}>{money(card.ball())}</Text>
      </View>
      {line("Bat", () => money(bat()))}
      <View style={{ height: 1, backgroundColor: colors.line }} />
      <View style={{ flexDirection: "row", alignItems: "center", gap: 8, minHeight: 24 }}>
        <Swap icon={off() ? { glyph: "circle" } : { lucide: "circle-check" }} size={17} tint={off() ? alpha(colors.text, 0.3) : colors.accent} lively />
        <Text style={{ flex: 1, fontSize: 14, color: off() ? colors.muted : colors.text }}>{off() ? `${Math.abs(off())}¢ too ${off() > 0 ? "much" : "little"}` : "That is it"}</Text>
        <Text style={{ fontSize: 16, fontWeight: "600", color: colors.text, fontVariant: ["tabular-nums"] }}>{money(sum())}</Text>
      </View>
    </Frame>
  );
}
