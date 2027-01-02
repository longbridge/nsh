import { mount, Scroll, signal, Text, View } from "nsh";

const given = signal<string | undefined>(undefined);
const props = {
  get contentClass() {
    return given();
  },
};

/** As tall as the scroll view, when it is laid out in it. */
const Tabs = (props: { id: string }) => (
  <View class="flex-row">
    <View testID={props.id} class="h-full"><Text>One</Text></View>
  </View>
);

/** Scroll views whose content has no class until the app gives one. */
mount(() => (
  <View>
    <Scroll horizontal class="h-11"><Tabs id="plain" /></Scroll>
    <Scroll horizontal class="h-11" contentClass={given()}><Tabs id="bound" /></Scroll>
    <Scroll horizontal class="h-11" {...props}><Tabs id="spread" /></Scroll>
    <View onPress={() => given.set("flex-row p-1")}><Text>Give</Text></View>
    <View onPress={() => given.set(undefined)}><Text>Take back</Text></View>
  </View>
));
