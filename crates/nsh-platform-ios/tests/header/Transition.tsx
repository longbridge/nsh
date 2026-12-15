// On iOS 26+, watch Edit and Done match across the push and pop.
import { mount, signal, Text, View } from "nsh";
import { createNavStack, NavPage, NavStack } from "nsh/base";

function App() {
  const nav = createNavStack<"profile" | "editor">(["profile"]);
  const shown = signal("Profile");
  return (
    <View style={{ flex: 1, paddingBottom: 34 }}>
      <NavStack state={nav} style={{ flex: 1 }}>
        {(route) =>
          route === "profile" ? (
            <NavPage
              title="Profile"
              ios={{
                headerRightItems: [
                  { key: "edit", transitionId: "editor", systemItem: "edit", onPress: () => nav.push("editor") },
                ],
              }}
            >
              <Text>Profile</Text>
            </NavPage>
          ) : (
            <NavPage
              title="Editor"
              ios={{
                headerRightItems: [
                  { key: "done", transitionId: "editor", systemItem: "done", onPress: () => nav.pop() },
                ],
              }}
              onTransitionEnd={({ closing }) => shown.set(closing ? "Profile" : "Editor")}
            >
              <Text>Editor</Text>
            </NavPage>
          )
        }
      </NavStack>
      <Text>{`Showing: ${shown()}`}</Text>
    </View>
  );
}

mount(App);
