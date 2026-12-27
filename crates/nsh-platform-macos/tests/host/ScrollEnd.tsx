// Two pages, the second with few of its `onScroll` events, and the events that
// end a scroll of theirs, each `untold` if `onScroll` had not told of its
// offset.
import { mount, Scroll, type ScrollEvent, type ScrollRef, signal, Text, View } from "nsh";
import { Window } from "nsh/desktop";

function Page(props: { name: string; throttle: number }) {
  let page!: ScrollRef;
  let told = 0;
  const heard = signal("");
  const end = (name: string) => (e: Pick<ScrollEvent, "offset">) =>
    heard.update((s) => `${s} ${name}${e.offset.y === told ? "" : " untold"}`);
  return (
    <View style={{ flex: 1 }}>
      <Text>{() => `${props.name}:${heard()}`}</Text>
      <View testID={`${props.name} to`} style={{ height: 24 }} onPress={() => page.scrollTo({ y: 400 })} />
      <Scroll
        ref={page}
        testID={props.name}
        style={{ flex: 1 }}
        scrollEventThrottle={props.throttle}
        onScroll={(e) => (told = e.offset.y)}
        onScrollDragEnd={end("lift")}
        onScrollEnd={end("end")}
      >
        <View style={{ height: 2000 }} />
      </Scroll>
    </View>
  );
}

mount(() => (
  <Window id="main" title="Scroll end">
    {() => (
      <View style={{ flex: 1, flexDirection: "row" }}>
        <Page name="every" throttle={0} />
        <Page name="few" throttle={5000} />
      </View>
    )}
  </Window>
));
