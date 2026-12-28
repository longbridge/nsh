import { computed, linkedSignal, Loading, mount, resource, signal, Text, View } from "nsh";
const planet = signal("Earth");
const resolvers: ((moons: string[]) => void)[] = [];
let loads = 0;
let aborted = 0;
function Panel() {
  const moons = computed(async ({ signal: abort }) => {
    const name = planet();
    loads++;
    abort.addEventListener("abort", () => {
      aborted++;
    });
    return await new Promise<string[]>((resolve) => {
      resolvers.push((m: string[]) => resolve(m.map((x) => `${x}@${name}`)));
    });
  });
  const first = linkedSignal(() => moons()?.[0] ?? "none");
  const size = computed(() => planet().length);
  const upper = resource(planet, (p) => p.toUpperCase());
  return (
    <Text>{`${moons.state()} ${moons.loading()} [${(moons() ?? []).join(",")}] ${first()} ${loads}/${aborted} ${size()} ${upper()}`}</Text>
  );
}
mount(() => (
  <View>
    <Loading fallback={<Text>waiting</Text>}>
      <Panel />
    </Loading>
  </View>
));
// Frame 1: the first load ends. Frame 2: the planet changes (a second load;
// the first, which has ended, is not aborted). Frame 3: it ends.
requestAnimationFrame(() => {
  resolvers[0](["Moon"]);
  requestAnimationFrame(() => {
    planet.set("Mars");
    requestAnimationFrame(() => resolvers[1](["Phobos", "Deimos"]));
  });
});
