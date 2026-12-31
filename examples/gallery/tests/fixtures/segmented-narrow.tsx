import { mount, signal, Text, View } from "nsh";
import { Segmented } from "../../../nsh-gallery-ui";

const words = ["Markdown", "HTML", "Extensions", "Side by side", "Selection", "Find"];
const few = ["One", "Two", "Three"];
const options = (labels: string[]) => labels.map((label) => ({ value: label, label }));

function App() {
  const picked = signal("Markdown");
  const other = signal("One");
  return (
    <View style={{ flex: 1, padding: 16, gap: 16 }}>
      <Segmented options={options(words)} value={picked()} onChange={(v) => picked.set(v)} fill />
      <Segmented options={options(few)} value={other()} onChange={(v) => other.set(v)} fill />
      <Text>{`Picked ${picked()}`}</Text>
    </View>
  );
}

mount(() => <App />);
