import { mount, signal, Text, View } from "nsh";

mount(() => {
  const status = signal("idle");
  return (
    <View class="flex-1">
      <View testID="source" dragValue="file" class="w-[80px] h-[80px]">
        <Text>Drag me</Text>
      </View>
      <View class="w-[80px] h-[80px]"
        onDragEnter={() => status.set("over")}
        onDragLeave={() => status.set("left")}
        onDrop={() => status.set("dropped")}>
        <Text>Target</Text>
      </View>
      <Text>{status()}</Text>
    </View>
  );
});
