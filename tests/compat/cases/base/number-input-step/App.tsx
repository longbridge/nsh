import { mount, signal, Text, View } from "nsh";
import { NumberInput } from "nsh/base";

mount(() => {
  const amount = signal<number | null>(0);
  return (
    <View style={{ flex: 1 }}>
      <NumberInput
        value={amount()}
        step={1.25e-12}
        onChange={({ value }) => amount.set(value)}
        accessibilityLabel="Amount"
        inputClass="w-[180px] h-[32px]"
        incrementButton={<Text>More</Text>}
      />
      <Text>{`Amount ${amount()}`}</Text>
    </View>
  );
});
