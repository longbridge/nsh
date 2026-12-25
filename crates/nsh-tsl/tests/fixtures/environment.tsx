import {
  appInfo,
  colorScheme,
  horizontalSizeClass,
  inputModality,
  lifecycle,
  mount,
  screenReaderEnabled,
  setColorScheme,
  split,
  Text,
  verticalSizeClass,
  View,
} from "nsh";

const info = appInfo();
const [own, others] = split({ a: 1, b: "x", c: true }, ["a", "c"] as const);
const parts = `${own.a} ${own.c} ${others.b} ${Object.keys(own).join(",")} ${Object.keys(others).join(",")}`;
let bad = "";
try {
  setColorScheme(("blue" as string) as "light");
} catch (e) {
  bad = e instanceof TypeError ? "TypeError" : "other";
}

function shown(): string {
  return [
    `size ${horizontalSizeClass()} ${verticalSizeClass()}`,
    `reader ${screenReaderEnabled()} ${lifecycle()} ${inputModality()}`,
    `scheme ${colorScheme()}`,
    `app ${info.name} ${info.development}`,
    `split ${parts}`,
    `bad ${bad}`,
  ].join("\n");
}

/** How often what reads only the appearance ran. */
let runs = 0;
function scheme(): string {
  runs++;
  return `ran ${runs} ${colorScheme()}`;
}

mount(() => (
  <View>
    <Text onPress={() => setColorScheme("dark")}>{shown()}</Text>
    <Text>{scheme()}</Text>
  </View>
));
