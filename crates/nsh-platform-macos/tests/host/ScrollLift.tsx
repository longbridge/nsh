// A row that snaps back and a page that refreshes, and where the fingers left
// each as they lifted: `untold` if `onScroll` had not told of that offset.
import { mount, Scroll, signal, Text, View } from "nsh";
import { Window } from "nsh/desktop";

mount(() => {
  const row = signal("");
  const page = signal("");
  const refreshes = signal(0);
  let told = 0;
  const left = (at: number) => `${Math.round(at)}${at === told ? "" : " untold"}`;
  return (
    <Window id="main" title="Scroll lift">
      {() => (
        <View style={{ flex: 1 }}>
          <Text>{() => `Row left at ${row()}`}</Text>
          <Scroll
            testID="row"
            horizontal
            contentInset={{ right: 420 }}
            snapToOffsets={[0]}
            style={{ height: 60 }}
            onScroll={(e) => (told = e.offset.x)}
            onScrollDragEnd={(e) => row.set(left(e.offset.x))}
          >
            <View style={{ width: 480, height: 60 }} />
          </Scroll>
          <Text>{() => `Page left at ${page()}, refreshed ${refreshes()} times`}</Text>
          <Scroll
            testID="page"
            style={{ flex: 1 }}
            refreshing={false}
            onRefresh={() => refreshes.update((n) => n + 1)}
            onScroll={(e) => (told = e.offset.y)}
            onScrollDragEnd={(e) => page.set(left(e.offset.y))}
          >
            <View style={{ height: 2000 }} />
          </Scroll>
        </View>
      )}
    </Window>
  );
});
