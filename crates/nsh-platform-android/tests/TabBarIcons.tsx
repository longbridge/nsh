import { colorScheme, mount, signal, Text, View } from "nsh";
import { TabBar, type TabBarItem } from "nsh/mobile";

const items: TabBarItem[] = [
  {
    title: "Library",
    svg: `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24">
      <path d="M4 4h4v16H4zM10 4h4v16h-4zM16 4h4v16h-4z" fill="#c31b3e"/>
    </svg>`,
  },
  {
    title: "Charts",
    icon: "android:ic_menu_help",
    svg: `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 16">
      <path d="M2 10h4v6H2zM10 5h4v11h-4zM18 0h4v16h-4z" fill="#187a60"/>
    </svg>`,
  },
  { title: "Search", icon: "android:ic_menu_search", svg: "<svg" },
];

function App() {
  const selected = signal(0);
  return (
    <View class="bg-background" style={{ flex: 1, paddingTop: 64 }}>
      <Text class="text-foreground" style={{ alignSelf: "center" }}>
        {`Appearance: ${colorScheme()}, selected: ${selected()}`}
      </Text>
      {/* The test presses a point in this container to reach a native tab. */}
      <View
        testID="tab-tap-target"
        onPress={() => {}}
        style={{ position: "absolute", left: 0, right: 0, bottom: 0 }}
      >
        <TabBar
          items={items}
          selectedIndex={selected()}
          onChange={({ index }) => selected.set(index)}
        />
      </View>
    </View>
  );
}

mount(App);
