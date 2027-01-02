import { mount, signal, Text, View } from "nsh";
import { ColorPicker, ColorSlider } from "nsh/base";

mount(() => {
  const rtl = signal(false);
  const ends = signal<string[]>([]);
  return (
    <View style={{ flex: 1, padding: 20 }}>
      <View style={{ width: 200, direction: rtl() ? "rtl" : "ltr" }}>
        <ColorPicker defaultValue="#000000" onChange={() => rtl.set(true)}
          onChangeEnd={({ formatted }) => ends.set([...ends(), formatted])}>
          <ColorSlider testID="red" colorSpace="rgb" channel="red" accessibilityLabel="Red"
            class="w-[200px] h-[20px] justify-center" trackClass="h-[10px]" thumbClass="size-[10px]" />
        </ColorPicker>
      </View>
      <Text>{`Ends ${ends().length} ${ends().join(", ")}`}</Text>
    </View>
  );
});
