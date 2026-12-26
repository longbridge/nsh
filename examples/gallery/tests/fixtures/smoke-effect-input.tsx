// Inputs in an effect that shows a picture of its content: what the user
// types has to reach the picture. Mod+J changes the view behind the inputs'
// opaque page, so the effect takes its picture again and nothing else moves.
// Mod+K adds a paragraph from the app while an animation runs beside the
// effect: the frame that sets the text then also takes the picture.
import { createAnimatedValue, keymap, mount, platform, ShaderEffect, signal, View } from "nsh";
import { Input } from "nsh/base";

const behind = signal(false);
const notes = signal("");
keymap.bind("mod+j", () => behind.set(!behind()));
const beside = createAnimatedValue(0);
let end = 0;
keymap.bind("mod+k", () => {
  end = 1 - end;
  beside.timing(end, { duration: 300 });
  setTimeout(() => notes.set(`${notes()}\nadded`), 100);
});

const source = "fn shade(uv: vec2f) -> vec4f { return sample_content(uv); }";

mount(() => (
  <View class="flex-1">
    <View testID={platform.os} class="w-1 h-1" style={{ transform: [{ translateX: beside }] }} />
    <ShaderEffect source={source} class="flex-1">
      <View class={`absolute inset-0 ${behind() ? "bg-black" : "bg-white"}`} />
      <View class="flex-1 p-4 gap-3 bg-white">
        <Input testID="line" placeholder="Name" autoCorrect={false} class="h-8 text-black caret-transparent" />
        <Input
          testID="area"
          placeholder="Notes"
          multiline
          value={notes()}
          onChange={(e) => notes.set(e.value)}
          scrollbar={false}
          autoCorrect={false}
          class="h-28 text-black caret-transparent"
        />
      </View>
    </ShaderEffect>
  </View>
));
