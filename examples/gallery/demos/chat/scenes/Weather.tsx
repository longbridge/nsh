import { createMotion, signal, Text, View } from "nsh";
import { Slider } from "nsh/base";
import { Area, Bar, Grid, Line, Plot, PlotAxis, PlotLabel } from "nsh/base/plot";
import { alpha, colors, focusRing, plotAxisText, plotBaseline, plotCrossLine, plotDotClass, plotHoverDot, plotWash, Segmented, terminal } from "../../../ui";
import { sliderFill, sliderLook } from "../../../../nsh-gallery-ui/slider";
import { at, DAY, jacket, type WeatherCard } from "../cards";
import { Frame } from "./Frame";

const HEIGHT = 132;

/** A day hour by hour: its warmth as a line, the chance of rain as bars under it. The hour picked gets the advice. */
export function Weather(props: { card: WeatherCard }) {
  const { card } = props;
  const appear = card.fresh ? 1 : undefined;
  const hover = signal<number | null>(null);
  const hour = () => hover() ?? card.hour();
  // The dot waits for the line to reach it.
  const dot = createMotion(card.fresh ? { enter: { duration: 200, delay: 700, keyframes: { opacity: [0, 1] } } } : {});
  const degrees = (temp: number) => `${Math.round(card.unit() === "C" ? temp : (temp * 9) / 5 + 32)}°`;
  // The day is made up; the time it is now is not.
  const now = new Date().getHours();
  /** The middle of an hour's band. */
  const x = (h: number) => `${((h + 0.5) / DAY.length) * 100}%` as const;
  return (
    <Frame
      title="Lisbon, an autumn day"
      note="Sample data, not a forecast"
      fresh={card.fresh}
      aside={
        <View>
          <Segmented size="small" options={[{ value: "C", label: "°C" }, { value: "F", label: "°F" }]} value={card.unit()} onChange={(v) => card.unit.set(v)} />
        </View>
      }
    >
      <View style={{ flexDirection: "row", alignItems: "flex-end", gap: 12 }}>
        <Text style={{ fontSize: 34, lineHeight: 38, fontWeight: "600", letterSpacing: -0.8, color: colors.text, fontVariant: ["tabular-nums"] }}>{degrees(DAY[hour()].temp)}</Text>
        <View style={{ flex: 1, paddingBottom: 2 }}>
          <Text style={{ fontSize: 14, lineHeight: 20, fontWeight: "500", color: colors.text }}>{jacket(hour()) ? "Take a jacket" : "No jacket needed"}</Text>
          <Text style={{ fontSize: 12, lineHeight: 16, color: colors.muted, fontVariant: ["tabular-nums"] }}>
            {at(hour())}, {DAY[hour()].rain}% chance of rain
          </Text>
        </View>
      </View>
      <View style={{ marginHorizontal: terminal ? 0 : 7 }}>
        <Plot
          data={DAY}
          y="temp"
          xScale={{ type: "band", paddingInner: 0.3, paddingOuter: 0.15 }}
          yScale={{ type: "linear", domain: [6, 25] }}
          y2Scale={{ type: "linear", domain: [0, 220] }}
          appearGeneration={appear}
          motion={{ appear: { duration: 800, easing: "easeOut" }, enter: { duration: 120 }, exit: { duration: 160 }, pointer: { stiffness: 420, damping: 40 } }}
          accessibilityLabel={`The day by the hour, from ${degrees(13)} to ${degrees(23)}, rain most likely at 20:00`}
          accessibilityValue={{ text: `${at(hour())}, ${degrees(DAY[hour()].temp)}, ${DAY[hour()].rain}% chance of rain` }}
          {...plotCrossLine()}
          dotClass={plotDotClass}
          onHoverChange={({ index }) => hover.set(index)}
          focusVisibleStyle={focusRing(4)}
          style={{ height: HEIGHT, marginBottom: 22 }}
        >
          <Grid y={[6]} style={plotBaseline()} />
          <Bar value="rain" scale="y2" cornerRadii={{ topLeft: 2, topRight: 2 }} style={{ fill: alpha(colors.info, 0.4) }} />
          <Area backgroundStyle={plotWash(colors.warn, 0.16)} hoverDotClass="hidden" />
          <Line style={{ stroke: colors.warn, strokeWidth: 2 }} hoverDotStyle={plotHoverDot(colors.warn)} />
          <View style={{ position: "absolute", top: 0, bottom: 0, left: x(now), width: 1, marginLeft: -0.5, backgroundColor: alpha(colors.text, 0.16), pointerEvents: "none" }} />
          {/* The hour picked below. */}
          <View style={{ position: "absolute", top: `${(1 - (DAY[card.hour()].temp - 6) / 19) * 100}%`, left: x(card.hour()), width: 0, height: 0, pointerEvents: "none", ...dot.style }}>
            <View style={{ position: "absolute", left: -5, top: -5, width: 10, height: 10, borderRadius: 5, borderWidth: 2, borderColor: colors.surface, backgroundColor: colors.warn }} />
          </View>
          <PlotLabel texts={[{ text: "Now", x: now, y: 25, align: now > 20 ? "right" : now < 3 ? "left" : "center", style: { ...plotAxisText(), paddingHorizontal: 4, backgroundColor: colors.surface } }]} />
          <PlotAxis tickValues={terminal ? [0, 6, 12, 18] : [0, 6, 12, 18, 23]} format={at} labelStyle={{ ...plotAxisText(), lineHeight: 13, paddingTop: 8 }} />
        </Plot>
      </View>
      <View style={{ flexDirection: "row", alignItems: "center", gap: 12 }}>
        <Text style={{ fontSize: 13, color: colors.muted }}>Going out at</Text>
        <Slider value={card.hour()} min={0} max={23} step={1} accessibilityLabel="Going out at" accessibilityValue={{ text: at(card.hour()) }} onChange={({ value }) => card.hour.set(value as number)} rangeStyle={sliderFill(0, card.hour() / 23)} {...sliderLook()} style={{ flex: 1 }} />
        <Text style={{ width: 40, fontSize: 13, color: colors.text, textAlign: "right", fontVariant: ["tabular-nums"] }}>{at(card.hour())}</Text>
      </View>
    </Frame>
  );
}
