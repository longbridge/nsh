import { mount, signal, Text, View } from "nsh";
import { Agent, Agents } from "test/agents";

type Answer = { installed: boolean };

mount(() => {
  const result = signal("none");
  // Shows what `run` gives, or what it throws.
  const show = (run: () => string) => {
    try {
      result.set(run());
    } catch (e) {
      result.set(`threw ${(e as Error).message}`);
    }
  };
  const wait = async (answer: unknown) => {
    try {
      result.set(`installed ${((await answer) as Answer).installed}`);
    } catch (e) {
      result.set(`rejected ${(e as Error).message}`);
    }
  };
  const quit = () => {
    Agents.quit();
    Agent.forget();
    result.set("quit");
  };
  return (
    <View>
      <Text>{`allowed ${Agents.allowed()}`}</Text>
      <Text>{result()}</Text>
      <View onPress={() => void wait(Agents.ask("setup"))}><Text>Ask</Text></View>
      <View onPress={() => void wait(Agent.find("rex"))}><Text>Find</Text></View>
      <View onPress={quit}><Text>Quit</Text></View>
      <View onPress={() => show(() => `name ${Agents.name()}`)}><Text>Name</Text></View>
      <View onPress={() => show(() => `count ${Agent.count()}`)}><Text>Count</Text></View>
    </View>
  );
});
