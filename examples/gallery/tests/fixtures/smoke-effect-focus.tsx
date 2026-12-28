// A black window with an input in an effect: macOS takes an all black picture
// from the window server for none, and draws the screenshot in the app's own
// process, as it does where the window server gives none (a sleeping display).
import { mount, platform, ShaderEffect, signal, Text, View } from "nsh";
import { Input } from "nsh/base";

const value = signal("");
const blurs = signal(0);
const source = "fn shade(uv: vec2f) -> vec4f { return vec4f(0.0, 0.0, 0.0, 1.0); }";

mount(() => (
  <View class="flex-1 bg-black">
    <View testID={platform.os} class="w-1 h-1" />
    <Text class="text-black">{`value: ${value()}, blurs: ${blurs()}`}</Text>
    <ShaderEffect source={source} class="flex-1">
      <Input
        testID="line"
        autoCorrect={false}
        value={value()}
        onChange={(e) => value.set(e.value)}
        onBlur={() => blurs.set(blurs() + 1)}
        class="h-8 text-black caret-transparent"
      />
    </ShaderEffect>
  </View>
));
