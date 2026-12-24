import { Canvas, mount, signal, Text, View, type ViewProps } from "nsh";

// A spread made by a call (`{...handlers()}`) on a component: made once,
// so the props it gives (a `ref`, handlers) share its state; made again
// when what it reads changes.
let made = 0;
const size = signal(1);
const report = signal("");
function handlers(): ViewProps {
  made++;
  return {
    ref: () => {},
    onLayout: () => {},
    style: { width: size() },
  };
}

// A stored object whose handlers take fewer parameters (and return
// `boolean` for `boolean | void`), spread on a component, as tsc allows.
const responder = {
  onStartShouldSetResponder: () => true,
  onResponderGrant: () => true,
};

function Box(props: ViewProps) {
  return <View {...props} />;
}

mount(() => (
  <View>
    <Box {...handlers()} />
    <Canvas {...responder} draw={() => {}} />
    <Text
      onPress={() => {
        report.set(`made ${made}`);
        size.set(2);
      }}
    >
      {report()}
    </Text>
  </View>
));
