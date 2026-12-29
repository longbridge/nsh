// An app that keeps files in its data directory: what it finds there, what
// it writes and reads back, and a picture shown from there.
import { readdir, readFile, writeFile } from "fs/promises";
import { Image, mount, signal, Text, View } from "nsh";
import { Window } from "nsh/desktop";

const found = signal("looking");
const saved = signal("nothing");
const picture = signal("loading");
const shown = signal(false);

const code = (e: Error & { code?: string }) => e.code ?? e.message;
const file = () => `${process.dataDir}/picture.png`;

readdir("${dataDir}").then(
  (names) => found.set(names.length ? names.join() : "empty"),
  (e) => found.set(code(e)),
);

async function save() {
  try {
    await writeFile("${dataDir}/note.txt", "Milk");
    saved.set(await readFile(`${process.dataDir}/note.txt`, "utf8"));
  } catch (e) {
    saved.set(code(e as Error));
  }
}

function show() {
  shown.set(true);
  Image.getSize(file()).then(
    () => picture.set("measured"),
    (e) => picture.set(code(e)),
  );
}

function App() {
  return (
    <View>
      <Text>{`data ${process.dataDir}`}</Text>
      <Text>{`found ${found()}`}</Text>
      <Text>{`saved ${saved()}`}</Text>
      <Text>{`picture ${picture()}`}</Text>
      <Text onPress={save}>Save</Text>
      <Text onPress={show}>Show</Text>
      {shown() && <Image src={file()} style={{ width: 20, height: 20 }} />}
    </View>
  );
}

mount(() => <Window id="main">{App}</Window>);
