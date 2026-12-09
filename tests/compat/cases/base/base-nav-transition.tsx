// A case of the API's test suite (docs/dev/compatibility.md): pages with a
// `screenTransition` (a type, and a type with options: a shared-element
// page growing its hero out of the view with the same `sharedElement` key
// on the page below), and the page's transition events as a platform
// reports them: `onTransitionStart` and `onTransitionEnd` around a push or
// a pop (`closing`), `onGestureCancel` when the user lets a back gesture
// go. Its script checks the events; the headless runtime runs no motion.
import { Text, View, signal } from "nsh";
import { Button, NavPage, NavStack, createNavStack } from "nsh/base";

const nav = createNavStack<string>(["list"]);
const heard = signal("none");

function List() {
  return (
    <NavPage {...{ testID: "list" }} screenTransition="fade">
      <View sharedElement="photo" style={{ width: 40, height: 40 }} />
      <Text>List page</Text>
    </NavPage>
  );
}

function Detail() {
  return (
    <NavPage
      {...{ testID: "detail" }}
      screenTransition={{ type: "shared", hero: "photo", duration: 400 }}
      onTransitionStart={(e) => heard.set(`start ${e.closing}`)}
      onTransitionEnd={(e) => heard.set(`end ${e.closing}`)}
      onGestureCancel={(e) => heard.set(`cancel ${e.closing}`)}
    >
      <View sharedElement="photo" style={{ width: 200, height: 200 }} />
      <Text>Detail page</Text>
    </NavPage>
  );
}

export default function BaseNavTransition() {
  return (
    <View style={{ flex: 1, paddingTop: 20 }}>
      <Text>{`Heard: ${heard()}`}</Text>
      <Button onPress={() => nav.push("detail")}>
        <Text>Open detail</Text>
      </Button>
      <NavStack state={nav} style={{ flex: 1 }}>
        {(route) => {
          if (route === "detail") return <Detail />;
          return <List />;
        }}
      </NavStack>
    </View>
  );
}
