// A case of the API's test suite (docs/dev/compatibility.md): the
// constructors of `Intl` ECMA-402 lets an app call without `new`, and those
// it does not; and the offset of UTC, written as an offset. Each check is a
// line `<name>=<result>` its script expects.
import { Text, View } from "nsh";

function check(name: string, f: () => unknown): string {
  try {
    return `${name}=${f()}`;
  } catch (e) {
    return `${name}=threw ${(e as Error).name}`;
  }
}

const lines = [
  check("intl.number", () => Intl.NumberFormat("en").format(1234.5)),
  check("intl.numberInstance", () => Intl.NumberFormat("en") instanceof Intl.NumberFormat),
  check("intl.date", () => Intl.DateTimeFormat("en", { timeZone: "UTC" }).format(new Date(0))),
  check("intl.utcOffset", () =>
    new Intl.DateTimeFormat("en", { timeZone: "UTC", timeZoneName: "longOffset" }).format(0).includes("GMT")),
  check("intl.timeZone", () => Intl.DateTimeFormat().resolvedOptions().timeZone.length > 0),
  check("intl.collator", () => ["b", "a"].sort(Intl.Collator("en").compare).join("")),
  // @ts-expect-error: these need `new`.
  check("intl.list", () => Intl.ListFormat("en")),
  // @ts-expect-error: these need `new`.
  check("intl.relative", () => Intl.RelativeTimeFormat("en")),
];

export default function WebIntl() {
  return <View style={{ flex: 1, paddingTop: 64 }}>{lines.map(line => <Text>{line}</Text>)}</View>;
}
