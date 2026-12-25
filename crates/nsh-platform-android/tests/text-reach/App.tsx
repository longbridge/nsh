import { mount, signal, Text, View } from "nsh";
import { MenuButton } from "nsh/base";

const items = [{ id: "share", label: "Share" }];

const saved = signal(0);

/** Menu buttons that need no view of their own, beside each other and a text; and texts that change. */
mount(() => (
  <View style={{ flex: 1, padding: 80, gap: 16 }}>
    <MenuButton accessibilityLabel="Sort" items={items}>
      <Text>By name</Text>
    </MenuButton>
    <MenuButton accessibilityLabel="Filter" items={items}>
      <View>
        <Text>Unread only</Text>
      </View>
    </MenuButton>
    <Text>Beside the menus</Text>
    <Text onPress={() => saved.set(saved() + 1)}>Save</Text>
    <Text accessibilityLiveRegion="polite">{`Saved ${saved()}`}</Text>
    <Text>{`Sent ${saved()}`}</Text>
  </View>
));
