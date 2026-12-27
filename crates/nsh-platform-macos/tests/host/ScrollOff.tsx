// A page that turns its scrolling off as soon as it is dragged, and the scroll
// events it hears.
import { mount, Scroll, signal, Text, View } from "nsh";
import { Window } from "nsh/desktop";

mount(() => {
  const scrollable = signal(true);
  const heard = signal("");
  const hear = (event: string) => heard.update((all) => `${all} ${event}`);
  return (
    <Window id="main" title="Scroll off">
      {() => (
        <View style={{ flex: 1 }}>
          <Text>{() => `Heard:${heard()}`}</Text>
          <Scroll
            testID="page"
            style={{ flex: 1 }}
            scrollable={scrollable()}
            onScrollDragStart={() => {
              hear("start");
              scrollable.set(false);
            }}
            onScrollDragEnd={() => hear("end")}
            onScrollEnd={() => hear("rest")}
          >
            <View style={{ height: 2000 }} />
          </Scroll>
        </View>
      )}
    </Window>
  );
});
