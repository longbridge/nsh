import { appInfo, effect, locale, mount, nativeModule, Text, View } from "nsh";
import { addTranslations, availableLocales, setLocale, t } from "nsh/i18n";

const lines: string[] = [];
const log = (...parts: unknown[]): void => {
  lines.push(parts.map((p) => String(p)).join(" "));
};
const failure = (f: () => void): string => {
  try {
    f();
  } catch (e) {
    return `${e.name}: ${e.message}`;
  }
  return "no error";
};

log(appInfo().name, appInfo().version);
log(availableLocales().join(","));
effect(() => log("effect", t("hello", { name: "Ann" }), locale()));
log(t("count", { n: 3 }), "|", t("hello", { name: "B", locale: "zh-CN" }), "|", t("nothing.there"));
log((1234567.891).toLocaleString(), new Intl.NumberFormat("de").format(1234567.891));
log(new Intl.NumberFormat("fr", { style: "currency", currency: "EUR" }).format(-12.5));

const at = new Date(Date.UTC(2026, 11, 26, 20, 5, 9));
const shown = (tag: string, zone: string): string =>
  new Intl.DateTimeFormat(tag, { dateStyle: "full", timeStyle: "long", timeZone: zone }).format(at);
log(shown("en-US", "America/New_York"));
log(shown("zh-CN", "Asia/Kolkata"));
log(at.toLocaleDateString("de", { timeZone: "UTC", weekday: "long", month: "long", day: "numeric" }));
log(
  new Intl.DateTimeFormat("en", { timeZone: "UTC", month: "short", day: "numeric" })
    .formatToParts(at)
    .map((p) => `${p.type}=${p.value}`)
    .join(","),
);
log(new Intl.ListFormat("zh", { type: "disjunction" }).format(["a", "b", "c"]));
log(new Intl.RelativeTimeFormat("de", { numeric: "auto" }).format(1, "day"));
log(["z", "ä", "a"].sort(new Intl.Collator("de").compare).join(""), "a".localeCompare("B"));
const resolved = new Intl.NumberFormat("de-CH", { maximumFractionDigits: 1 }).resolvedOptions();
log(resolved.locale, resolved.maximumFractionDigits);
log(failure(() => new Intl.DateTimeFormat("en", { timeZone: "Nowhere/Town" })));
log(failure(() => new Intl.NumberFormat("not a tag")));

setLocale("zh-CN");
log("now", locale(), (1234.5).toLocaleString(undefined, { style: "currency", currency: "CNY" }));
addTranslations({ "zh-CN": { bye: "再见" }, ja: { bye: "さようなら" } });
log(t("bye"), t("bye", { locale: "ja" }), availableLocales().join(","));
log(failure(() => setLocale("!!")));
setLocale(null);

interface Shop {
  Counts: { double(n: number): number };
  Price: { new (amount: number): { amount: number } };
  Prices: { half(n: number): number };
}
const shop = nativeModule<Shop>("test/shop");
log(shop.Counts.double(21), shop.Prices.half(5), new shop.Price(7).amount, nativeModule("test/shop") === shop);
log(failure(() => nativeModule("test/none")));

function App() {
  return (
    <View>
      <Text>{lines.join("\n")}</Text>
    </View>
  );
}

mount(() => <App />);
