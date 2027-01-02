import { mount, signal, Text, View } from "nsh";
import { ColorPicker, ColorSlider } from "nsh/base";

mount(() => {
  const rtl = signal(false);
  const ends = signal<string[]>([]);
  return (
    <View style={{ flex: 1, padding: 20, gap: 12 }}>
      <View onPress={() => rtl.set(!rtl())} focusable={false} style={{ height: 24 }}>
        <Text>Flip</Text>
      </View>
      <View style={{ width: 200, direction: rtl() ? "rtl" : "ltr" }}>
        <ColorPicker defaultValue="#330000" onChangeEnd={({ formatted }) => ends.set([...ends(), formatted])}>
          <ColorSlider testID="red" colorSpace="rgb" channel="red" accessibilityLabel="Red"
            class="w-[200px] h-[20px] justify-center" trackClass="h-[10px]" thumbClass="size-[10px]" />
          <ColorSlider testID="vertical" colorSpace="rgb" channel="red" axis="vertical" accessibilityLabel="Vertical"
            class="w-[20px] h-[200px] items-center" trackClass="w-[10px] h-full" thumbClass="size-[10px]" />
        </ColorPicker>
      </View>
      <Text>{`Ends ${ends().join(", ")}`}</Text>
    </View>
  );
});
