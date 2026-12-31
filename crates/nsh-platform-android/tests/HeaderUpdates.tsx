import { mount, signal, Text, View } from "nsh";
import { createNavStack, Input, NavPage, NavStack } from "nsh/base";

function App() {
  const query = signal("");
  const focused = signal(false);
  const blurs = signal(0);
  const nav = createNavStack<{ name: string }>([{ name: "search" }]);
  return (
    <NavStack state={nav} style={{ flex: 1 }}>
      {() => (
        <NavPage
          title="Search"
          headerTitle={
            <Input
              testID="search"
              value={query()}
              placeholder="Search"
              onChange={(e) => query.set(e.value)}
              onFocus={() => focused.set(true)}
              onBlur={() => {
                focused.set(false);
                blurs.set(blurs() + 1);
              }}
              style={{ width: 180, height: 40 }}
            />
          }
          headerRight={query() ? <Text style={{ padding: 8 }}>Clear</Text> : undefined}
        >
          <Text style={{ padding: 16 }}>{`query=${query()} focused=${focused()} blurs=${blurs()}`}</Text>
        </NavPage>
      )}
    </NavStack>
  );
}

mount(App);
