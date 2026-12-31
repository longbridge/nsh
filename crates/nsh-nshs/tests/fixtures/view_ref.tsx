// A view's ref as a component's prop, once the view is in a tree with
// others and has handlers.
import { mount, Scroll, Text, View } from "nsh";
import type { ScrollRef } from "nsh";
import { Scrollbar } from "nsh/base";

function App() {
  let list: ScrollRef | undefined;
  return (
    <View>
      <Scroll ref={list} onScroll={() => {}}>
        <Text>one</Text>
        <Text>two</Text>
      </Scroll>
      <Scrollbar scroll={list} />
    </View>
  );
}

mount(() => <App />);
