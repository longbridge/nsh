// A shortcut opens a popover whose single-line search input takes the focus
// as it mounts (`autoFocus`) and again in `onOpen` (#5397). The input took
// the focus before its overlay moved into its own window, and the keys typed
// next went to the main window: neither input changed.
import { keymap, mount, signal, Text, View, type ViewRef } from "nsh";
import { Input, Popover } from "nsh/base";

const open = signal(false);
const composer = signal("");
const search = signal("");
keymap.bind(
  { "mod+shift+m": () => open.set(!open()) },
  { when: "always", overFocused: true },
);

mount(() => {
  let searchRef: ViewRef | undefined;
  return (
    <View class="flex-1 p-4 justify-end bg-black">
      <Input
        testID="composer"
        autoFocus
        class="h-10 text-white"
        value={composer()}
        onChange={(e) => composer.set(e.value)}
      />
      <Popover
        open={open()}
        onOpenChange={(e) => open.set(e.open)}
        onOpen={() => searchRef?.focus()}
        closeOnEscape
        trigger={
          <View testID="trigger" role="button">
            <Text class="text-white">model</Text>
          </View>
        }
      >
        <View class="w-60 h-30 p-2 bg-gray-800">
          <If when={open()}>
            {() => (
              <Input
                testID="search"
                autoFocus
                ref={(r) => (searchRef = r)}
                class="h-8 w-56 text-white"
                value={search()}
                onChange={(e) => search.set(e.value)}
              />
            )}
          </If>
        </View>
      </Popover>
    </View>
  );
});
