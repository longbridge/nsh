import { signal, Text, untracked, View } from "nsh";
import { Area, Bar, Grid, Line, Plot, PlotAxis } from "nsh/base/plot";
import { chart, colors, focusRing, plotAxisText, plotBaseline, plotCrossLine, plotDotClass, plotGrid, plotHoverDot, plotWash, Segmented, terminal, TERMINAL_COLUMN } from "../../../ui";
import { DAYS, FOCUS, type PlotCard, spell, total } from "../cards";
import { Frame } from "./Frame";

const TOP = 140;
const AXIS = terminal ? 6 * TERMINAL_COLUMN : 34;

/** A week of focus as bars or a line. The bars grow in once; another week moves them to its own heights. */
export function FocusPlot(props: { card: PlotCard }) {
  const { card } = props;
  const appear = card.fresh ? 1 : undefined;
  const hover = signal<number | null>(null);
  const rows = () => FOCUS[card.week()].map((minutes, i) => ({ day: DAYS[i], minutes }));
  const week = () => (card.week() === "this" ? "this week" : "last week");
  const bars = () => card.mark() === "bars";
  return (
    <Frame
      title="Focus time"
      note="Sample data, minutes a day"
      fresh={card.fresh}
      aside={
        <View>
          <Segmented size="small" options={[{ value: "bars", label: "Bars" }, { value: "line", label: "Line" }]} value={card.mark()} onChange={(v) => card.mark.set(v)} />
        </View>
      }
    >
      <View style={{ flexDirection: "row", alignItems: "baseline", gap: 8 }}>
        <Text style={{ fontSize: 24, lineHeight: 30, fontWeight: "600", letterSpacing: -0.4, color: colors.text, fontVariant: ["tabular-nums"] }}>{hover() === null ? spell(total(card.week())) : spell(rows()[hover()!].minutes)}</Text>
        <Text style={{ fontSize: 13, color: colors.muted }}>{hover() === null ? week() : `${rows()[hover()!].day}, ${week()}`}</Text>
      </View>
      <Plot
        data={rows()}
        y="minutes"
        xScale={{ type: "band", paddingInner: 0.42, paddingOuter: 0.21, maxBandWidth: 44 }}
        yScale={{ type: "linear", domain: [0, TOP] }}
        appearGeneration={appear}
        motion={{ appear: { duration: 700, easing: "easeOut" }, update: { duration: 420, easing: "easeInOut" }, enter: { duration: 120 }, exit: { duration: 160 }, pointer: { stiffness: 420, damping: 40 } }}
        accessibilityLabel={`Focus time ${week()}, ${spell(total(card.week()))} in all`}
        accessibilityValue={{ text: hover() === null ? undefined : `${rows()[hover()!].day}, ${spell(rows()[hover()!].minutes)}` }}
        {...plotCrossLine({ band: true })}
        dotClass={plotDotClass}
        onHoverChange={({ index }) => hover.set(index)}
        focusVisibleStyle={focusRing(4)}
        style={{ height: 150, marginRight: AXIS, marginBottom: 22 }}
      >
        <Grid y={[50, 100]} style={plotGrid()} />
        <Grid y={[0]} style={plotBaseline()} />
        <If when={bars()} else={
          <>
            <Area curve="linear" backgroundStyle={plotWash(chart.s1)} hoverDotClass="hidden" />
            <Line curve="linear" style={{ stroke: chart.s1, strokeWidth: 2 }} hoverDotStyle={plotHoverDot(chart.s1)} />
          </>
        }>
          <Bar cornerRadii={{ topLeft: 4, topRight: 4 }} stagger={untracked(() => (appear ? 0.4 : 0))} inactiveOpacity={0.5} style={{ fill: chart.s1 }} />
        </If>
        <PlotAxis placement="right" tickValues={[0, 50, 100]} labelStyle={{ ...plotAxisText(), width: AXIS, textAlign: "right" }} />
        <PlotAxis format={(i) => DAYS[i]} labelStyle={{ ...plotAxisText(), lineHeight: 13, paddingTop: 8 }} />
      </Plot>
      <View style={{ alignSelf: "flex-start" }}>
        <Segmented size="small" options={[{ value: "this", label: "This week" }, { value: "last", label: "Last week" }]} value={card.week()} onChange={(v) => card.week.set(v)} />
      </View>
    </Frame>
  );
}
