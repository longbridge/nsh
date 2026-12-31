import { type JSX, Text, View } from "nsh";
import { colors, finish, radius, terminal } from "../../../ui";
import { Rise } from "../controls";

/** The card a live view sits in: what it is, where its data is from, a control beside them. */
export function Frame(props: { title: string; note: string; fresh: boolean; aside?: JSX.Element; children: JSX.Element }) {
  return (
    <Rise
      still={!props.fresh}
      style={{ borderRadius: terminal ? 0 : radius.inset, borderCurve: "continuous", borderWidth: 1, borderColor: colors.border, backgroundColor: colors.surface, ...finish.card, overflow: "hidden", padding: terminal ? 0 : 16, gap: terminal ? 0 : 14 }}
    >
      <View style={{ flexDirection: "row", flexWrap: "wrap", alignItems: "center", columnGap: 12, rowGap: 10 }}>
        <View style={{ flexGrow: 1, flexShrink: 1, flexBasis: 150, gap: terminal ? 0 : 2 }}>
          <Text style={{ fontSize: 14, fontWeight: "600", color: colors.text }}>{props.title}</Text>
          <Text style={{ fontSize: 12, lineHeight: 16, color: colors.muted }}>{props.note}</Text>
        </View>
        {props.aside}
      </View>
      {props.children}
    </Rise>
  );
}
