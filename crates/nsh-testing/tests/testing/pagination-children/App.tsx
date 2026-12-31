import { mount, signal, Text, View } from "nsh";
import { Pagination } from "nsh/base";

const first = signal(true);
const pages = signal(5);

function App() {
  return (
    <View>
      <View onPress={() => first.set(!first())}>
        <Text>First</Text>
      </View>
      <View onPress={() => pages.set(pages() + 2)}>
        <Text>Pages</Text>
      </View>
      <Pagination class="flex-row" page={6} totalPages={12} visiblePages={pages()}>
        {first() ? <Text>words</Text> : null}
        <Text>the end</Text>
      </Pagination>
    </View>
  );
}

mount(App);
