// A case of the API's test suite (docs/dev/compatibility.md): the keys of
// `Calendar` of `nsh/base` over days the app's function disables
// (`disabledMatcher`), which is asked about them in a later JS turn. Its
// script checks it.
import { Text, View, signal } from "nsh";
import { Calendar } from "nsh/base";

const holidays = (date: string) => date >= "2026-12-28" && date <= "2027-02-03";

function App() {
  const picked = signal("none");
  return (
    <View style={{ flex: 1, padding: 20, gap: 4 }}>
      <Text>{`Picked: ${picked()}`}</Text>
      <Calendar
        defaultValue="2026-12-27"
        disabledMatcher={holidays}
        onChange={({ value }) => picked.set(String(value))}
      />
    </View>
  );
}

export default App;
