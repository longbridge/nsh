// A scope keeps its children while its tokens change, and its sibling
// still reads the surface. The inner provider overrides only the radius.
import { Text, ThemeProvider, View, cleanup, setColorScheme, setTheme, signal, token } from "nsh";

function Swatch() {
  const count = signal(0);
  return (
    <View testID="swatch" class="bg-up rounded-(--radius-card)" onPress={() => count.set(count() + 1)}>
      <Text>{() => `local ${token("up")} ${token("radius-card")} ${count()}`}</Text>
    </View>
  );
}

export default function BaseScopedTheme() {
  const active = signal(true);
  const brand = {
    cssVars: {
      light: { up: "#112233", "m3-primary": "#00695c" },
      dark: { up: "#bbccdd" },
    },
  };
  cleanup(() => {
    setColorScheme("system");
    setTheme(null);
  });
  return (
    <View style={{ paddingTop: 64 }}>
      <ThemeProvider theme={active() ? brand : null} class="bg-up" testID="outer">
        <View testID="brand" class="bg-m3-primary" style={{ height: 8 }} />
        <ThemeProvider theme={{ cssVars: { theme: { "radius-card": "6px" } } }}>
          <Swatch />
        </ThemeProvider>
        <ThemeProvider theme={{ cssVars: { dark: { up: "#eeddcc" } } }}>
          <Text>{() => `partial ${token("up")}`}</Text>
        </ThemeProvider>
        <Text>{() => `outer ${token("up")} ${token("radius-card")}`}</Text>
      </ThemeProvider>
      <View class="bg-up" testID="outside">
        <Text>{() => `outside ${token("up")}`}</Text>
      </View>
      <View testID="toggle" onPress={() => active.set(!active())}><Text>Toggle scope</Text></View>
      <View testID="dark" onPress={() => setColorScheme("dark")}><Text>Dark</Text></View>
      <View testID="global" onPress={() => setTheme({ cssVars: { theme: { up: "#884422", "m3-primary": "#445566" } } })}>
        <Text>Change the app theme</Text>
      </View>
    </View>
  );
}
