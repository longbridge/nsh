import { mount, signal, Text, View } from "nsh";
import { Agents } from "test/agents";

type Answer = { installed: boolean };

mount(() => {
  const result = signal("none");
  const ask = async () => {
    try {
      const answer = (await Agents.ask("setup")) as Answer;
      result.set(`installed ${answer.installed}`);
    } catch (e) {
      result.set(`rejected ${(e as Error).message}`);
    }
  };
  const quit = () => {
    Agents.quit();
    result.set("quit");
  };
  const name = () => {
    try {
      result.set(`name ${Agents.name()}`);
    } catch (e) {
      result.set(`threw ${(e as Error).message}`);
    }
  };
  return (
    <View>
      <Text>{`allowed ${Agents.allowed()}`}</Text>
      <Text>{result()}</Text>
      <View onPress={() => void ask()}><Text>Ask</Text></View>
      <View onPress={quit}><Text>Quit</Text></View>
      <View onPress={name}><Text>Name</Text></View>
    </View>
  );
});
