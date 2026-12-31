// Pages across and pages down, each filled by buttons from edge to edge.
import { List, mount, signal, Text, View } from "nsh";

const picked = signal("none");
const pages = ["a", "b", "c"];
const buttons = [0, 1, 2, 3, 4, 5, 6];

const Button = (props: { id: string; class: string }) => (
  <View testID={props.id} role="button" class={props.class} onPress={() => picked.set(props.id)}>
    <Text>{props.id}</Text>
  </View>
);

mount(() => (
  <View class="flex-1 pt-[env(safe-area-inset-top)]">
    <Text>{`picked ${picked()}`}</Text>
    <List horizontal pagingEnabled scrollbar={false} class="w-[390px] h-[40px]" each={pages}
      keyExtractor={(page) => page} initialScrollIndex={1} estimatedItemSize={390}>
      {(page) => (
        <View class="flex-row w-[390px] h-[40px]">
          {buttons.map((i) => <Button id={`across-${page()}${i}`} class="flex-1" />)}
        </View>
      )}
    </List>
    <List pagingEnabled scrollbar={false} class="w-[390px] h-[210px]" each={pages}
      keyExtractor={(page) => page} initialScrollIndex={1} estimatedItemSize={210}>
      {(page) => (
        <View class="w-[390px] h-[210px]">
          {buttons.map((i) => <Button id={`down-${page()}${i}`} class="h-[30px]" />)}
        </View>
      )}
    </List>
  </View>
));
