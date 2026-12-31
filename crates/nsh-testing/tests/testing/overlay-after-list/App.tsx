// An overlay right after a list, in the Tab order: the rows, then the overlay.
import { host, List, mount, Overlay, Scroll, signal, Text, View } from "nsh";
import { Button } from "nsh/base";

const own = host.params?.list === "own";
const rows = signal(Array.from({ length: own ? 12 : 3 }, (_, i) => i + 1));
const trail = signal("");

const Stop = (props: { name: string; onPress?: () => void }) => (
  <Button
    accessibilityLabel={props.name}
    class="h-11 w-24"
    onFocusIn={() => trail.set(`${trail()} > ${props.name}`)}
    onPress={() => props.onPress?.()}
  >
    <Text>{props.name}</Text>
  </Button>
);

mount(() => (
  <View class="flex-1">
    <Text>{`trail${trail()}`}</Text>
    <Stop name="Delete last" onPress={() => rows.set(rows().slice(0, -1))} />
    <If
      when={own}
      else={
        <Scroll class="flex-1">
          <List viewport="parent" each={rows()} estimatedItemSize={44}>
            {(row) => <Stop name={`Row ${row()}`} />}
          </List>
        </Scroll>
      }
    >
      <List
        class="h-24"
        horizontal={host.params?.horizontal === true}
        inverted={host.params?.inverted === true}
        each={rows()}
        estimatedItemSize={44}
      >
        {(row) => <Stop name={`Row ${row()}`} />}
      </List>
    </If>
    <Overlay class="inset-x-0 bottom-0">
      <Stop name="Undo" />
    </Overlay>
  </View>
));
