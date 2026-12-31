import { mount, Scroll, Text, View } from "nsh";
import { createNavStack, NavPage, NavStack } from "nsh/base";

/** `Bare` pages hide the header, `Plain` ones show a small title, and
 * `Large` ones a large title. */
type Page = "Bare" | "Plain" | "Large";

function App() {
  const nav = createNavStack<Page>(["Plain"]);
  const Button = (props: { label: string; onPress: () => void }) => (
    <View role="button" onPress={props.onPress} style={{ height: 44, justifyContent: "center", paddingHorizontal: 8 }}>
      <Text>{props.label}</Text>
    </View>
  );
  return (
    <View testID="window" style={{ flex: 1, backgroundColor: "#ffffff" }}>
      <NavStack state={nav} style={{ flex: 1 }}>
        {(page) => (
          <NavPage
            title="HHH"
            headerVisible={page !== "Bare"}
            headerLargeTitle={page === "Large"}
            headerShadowVisible={false}
          >
            <Scroll style={{ flex: 1, backgroundColor: "#ffffff" }}>
              <View style={{ height: 400, justifyContent: "flex-end" }}>
                <Text>{`Page ${page}`}</Text>
              </View>
            </Scroll>
          </NavPage>
        )}
      </NavStack>
      <View style={{ flexDirection: "row", flexWrap: "wrap", paddingBottom: 34 }}>
        <Button label="Show Bare" onPress={() => nav.setRoutes(["Bare"])} />
        <Button label="Show Plain" onPress={() => nav.setRoutes(["Plain"])} />
        <Button label="Show Large" onPress={() => nav.setRoutes(["Large"])} />
        <Button label="Push Large" onPress={() => nav.push("Large")} />
        <Button label="Push Bare" onPress={() => nav.push("Bare")} />
        <Button label="Pop" onPress={() => nav.pop()} />
      </View>
    </View>
  );
}

mount(App);
