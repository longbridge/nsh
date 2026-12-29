import { Scroll, Text, type ViewRef } from "nsh";
import { Tab, Tabs } from "nsh/base";
import { play } from "./sound";
import { colors, focusRing, TERMINAL_ROW, terminal } from "./theme";
import { segmentedLook } from "./look/tabs";

/**
 * Segments with a thumb that springs to the selected one (`count`
 * shows a quiet number after a label): `nsh/base`'s `Tabs`, a tab per
 * segment, in `segmentedLook`. With a pointer it is as wide as its labels
 * (30 points high, 12-point type, the thumb's corners 6 and the track's 8);
 * on a touch screen, or with `fill`, it spans the row and its segments
 * share it equally, their labels centered; labels that do not fit it keep
 * their width and scroll inside the track, a segment pressed coming as
 * near its middle as the ends allow (only a press scrolls it, not a value
 * the app sets, so start with one that shows). The terminal shows the segments on one row as wide as their words
 * (`fill` too), the selected one as its selection, without the track.
 *
 * The thumb is the list's indicator: the core places it on the selected
 * tab and springs it to the next one natively, as its own frame alone, so
 * what the value shows (a page's content) changes at once in the same
 * commit, and with reduced motion it moves at once too.
 */
export function Segmented<T extends string>(props: {
  options: readonly { value: T; label: string; count?: number }[];
  value: T;
  onChange: (value: T) => void;
  size?: "small" | "regular";
  fill?: boolean;
}) {
  if (terminal) {
    return (
      <Tabs style={{ height: TERMINAL_ROW, flexDirection: "row" }}>
        <Each of={props.options}>
          {(option) => (
            <Tab
              selected={props.value === option().value}
              onPress={() => {
                if (option().value !== props.value) {
                  play("select");
                  props.onChange(option().value);
                }
              }}
              style={{ flexDirection: "row", alignItems: "center", gap: 8 }}
            >
              <Text style={{ numberOfLines: 1, fontSize: 13, fontWeight: "500", color: props.value === option().value ? colors.text : colors.muted }}>
                {option().label}
              </Text>
              <If when={option().count !== undefined}>
                <Text style={{ fontSize: 12, color: colors.faint, fontVariant: ["tabular-nums"] }}>{option().count}</Text>
              </If>
            </Tab>
          )}
        </Each>
      </Tabs>
    );
  }
  // The size and `fill` are read once, as a control's shape is.
  const look = segmentedLook({ size: props.size, fill: props.fill });
  const strip = () => (
    <Tabs class={look.class} style={look.spread ? look.stripStyle : look.style} indicatorClass={look.indicatorClass} indicatorStyle={look.indicatorStyle}>
      <Each of={props.options}>
        {(option) => {
          let segment: ViewRef | undefined;
          return (
            <Tab
              ref={(r) => (segment = r)}
              selected={props.value === option().value}
              onPress={() => {
                if (look.spread) segment?.reveal({ vertical: "nearest", horizontal: "center" });
                if (option().value !== props.value) {
                  play("select");
                  props.onChange(option().value);
                }
              }}
              {...look.segment({ selected: () => props.value === option().value })}
              // Inside the track's padding, which the scroll view clips to.
              focusVisibleStyle={look.spread ? { ...focusRing(), outlineWidth: 2 } : focusRing()}
            >
              <Text {...look.label(() => props.value === option().value)}>{option().label}</Text>
              <If when={option().count !== undefined}>
                <Text style={look.count}>{option().count}</Text>
              </If>
            </Tab>
          );
        }}
      </Each>
    </Tabs>
  );
  if (!look.spread) return strip();
  // The track stays in place, its ends round, and the segments scroll inside it. Labels that fit stay put
  // under a drag (`bounces`), and with the keyboard up this scroll view does not hold a press back.
  return (
    <Scroll horizontal bounces={false} keyboardShouldPersistTaps="handled" scrollbar={false} style={look.trackStyle} contentStyle={{ flexGrow: 1 }}>
      {strip()}
    </Scroll>
  );
}
