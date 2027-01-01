import { Animated, AnimatedNode, AnimatedValue, Canvas, mount, signal, View } from "nsh";

// Each step is a press: what it lets go of is released once collected.
const step = signal(0);

// 1: a value nothing binds, with a node derived from it.
let loose: AnimatedNode | null = new AnimatedValue(101).mul(2);

// 2: an endless loop does not keep its value.
let looped: AnimatedValue | null = new AnimatedValue(102);
Animated.loop(Animated.timing(looped, { toValue: 1 })).start();

// 3: a composite kept keeps its value.
let composite: any = Animated.sequence([Animated.timing(new AnimatedValue(103), { toValue: 1 }), Animated.delay(5)]);

// The same operation makes one node, which goes with its last object. (A
// `diffClamp` is kept by what it was made of, which it reads.)
const base = new AnimatedValue(104);
let twice: AnimatedNode[] = [base.mul(3), base.mul(3)];
let clamped: AnimatedNode | null = new AnimatedValue(105).diffClamp(0, base).add(1);

mount(() => (
  <View>
    <View
      style={
        step() < 2
          ? [
              { opacity: new AnimatedValue(200) },
              {
                opacity: new AnimatedValue(201),
                transform: [{ translateX: new AnimatedValue(202) }],
                scale: new AnimatedValue(203).mul(4),
              },
            ]
          : { padding: 1 }
      }
      onPress={() => {
        const n = step() + 1;
        step.set(n);
        if (n === 1) {
          loose = null;
          looped = null;
          twice = [twice[0]];
          clamped = null;
        } else if (n === 2) {
          composite = null;
          twice = [];
        } else {
          twice = [base.mul(3)];
        }
      }}
    />
    <If when={step() < 2}>
      <Canvas
        style={{ width: 10, height: 10 }}
        draw={(cx) => cx.fillRect(new AnimatedValue(300), 0, 5, 5)}
      />
    </If>
  </View>
));
