// What the assistant does while it builds: a short timeline, the step it is
// on the clearest, each ticked off as it ends.
import { type Accessor, Text, View } from "nsh";
import { colors, Spinner, terminal, TERMINAL_COLUMN } from "../../ui";
import { Rise, SETTLE, Swap } from "./controls";
import type { Step } from "./store";

const ICON = 18;

function State(props: { step: Step }) {
  const s = () => props.step.state;
  if (terminal) return <Text style={{ width: 2 * TERMINAL_COLUMN, color: s() === "done" ? colors.accent : colors.muted }}>{s() === "done" ? "✓" : s() === "running" ? "•" : s() === "stopped" ? "×" : "·"}</Text>;
  return (
    <View style={{ width: ICON, height: 20, alignItems: "center", justifyContent: "center" }}>
      <If when={s() === "running"} else={
        <If when={s() === "waiting"} else={<Swap icon={{ lucide: s() === "done" ? "circle-check" : "circle-x" }} size={16} tint={s() === "done" ? colors.accent : colors.faint} />}>
          <View style={{ width: 7, height: 7, borderRadius: 4, borderWidth: 1.5, borderColor: colors.faint }} />
        </If>
      }>
        <Spinner size={14} tint={colors.accent} />
      </If>
    </View>
  );
}

export function Timeline(props: { steps: Step[]; live: boolean }) {
  const last = (i: number) => i === props.steps.length - 1;
  const row = (step: Accessor<Step>, i: Accessor<number>) => (
    <Rise index={i()} still={!props.live} style={{ flexDirection: "row", gap: terminal ? 0 : 10 }}>
      <View style={{ alignItems: "center" }}>
        <State step={step()} />
        <If when={!last(i()) && !terminal}>
          {/* The way to the next step, drawn as this one ends. */}
          <View style={{ flex: 1, width: 1.5, minHeight: 8, marginVertical: 2, backgroundColor: colors.border }}>
            <View
              style={{
                flex: 1,
                backgroundColor: colors.accent,
                opacity: 0.55,
                transformOrigin: "top",
                transform: [{ scaleY: step().state === "done" ? 1 : 0 }],
                transitionProperty: "transform",
                transitionDuration: 360,
                transitionTimingFunction: SETTLE,
              }}
            />
          </View>
        </If>
      </View>
      <View style={{ flex: 1, flexDirection: "row", flexWrap: "wrap", columnGap: 8, paddingBottom: last(i()) || terminal ? 0 : 10 }}>
        <Text
          style={{
            fontSize: 14,
            lineHeight: 20,
            fontWeight: step().state === "running" ? "600" : "400",
            color: step().state === "running" ? colors.text : step().state === "waiting" ? colors.faint : colors.muted,
            transitionProperty: "color",
            transitionDuration: 240,
          }}
        >
          {step().title}
        </Text>
        <If when={step().note && step().state !== "waiting"}>
          <Text style={{ flexShrink: 1, fontSize: 13, lineHeight: 20, color: colors.faint, fontVariant: ["tabular-nums"] }}>{step().note}</Text>
        </If>
      </View>
    </Rise>
  );
  return (
    <View accessibilityLabel="Steps">
      <Each of={props.steps} key={(s) => s.id}>
        {row}
      </Each>
    </View>
  );
}
