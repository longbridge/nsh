import { mount, signal, Text, View } from "nsh";

mount(() => {
  const mode = signal<"bezier" | "spring" | "none-prop" | "cleared">("bezier");

  return (
    <View style={{ flex: 1, padding: 20, gap: 12 }}>
      <View testID="plain" style={{ width: 80, height: 24, backgroundColor: "#112233" }} />

      <View
        testID="dynamic"
        class={mode() === "cleared" ? "transition-none" : undefined}
        style={
          mode() === "bezier"
            ? {
                width: 100,
                height: 32,
                transitionProperty: "opacity, transform",
                transitionDuration: 140,
                transitionDelay: 25,
                transitionTimingFunction: "cubic-bezier(0.2, 0, 0, 1)",
              }
            : mode() === "spring"
              ? {
                  width: 100,
                  height: 32,
                  transitionProperty: "all",
                  transitionDelay: "40ms",
                  transitionTimingFunction: "spring(620, 36, 1.5)",
                }
              : mode() === "none-prop"
                ? {
                    width: 100,
                    height: 32,
                    transitionProperty: "none",
                  }
                : { width: 100, height: 32 }
        }
      />

      <View
        testID="tailwind-spring"
        class="transition-transform ease-spring-[620,36]"
        style={{ width: 80, height: 24 }}
      />

      <View
        testID="groups"
        style={{
          width: 80,
          height: 24,
          transitionProperty: "background-color, box-shadow, border-radius, clip-path, mask-image, filter",
          transitionDuration: "0.2s",
          transitionTimingFunction: "linear",
        }}
      />

      <View testID="to-spring" onPress={() => mode.set("spring")} style={{ height: 24 }}>
        <Text>Spring</Text>
      </View>
      <View testID="to-none-prop" onPress={() => mode.set("none-prop")} style={{ height: 24 }}>
        <Text>None prop</Text>
      </View>
      <View testID="to-cleared" onPress={() => mode.set("cleared")} style={{ height: 24 }}>
        <Text>Clear</Text>
      </View>
    </View>
  );
});
