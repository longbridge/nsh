import { host, Image, mount, signal, Text, View } from "nsh";
import { Extensions } from "nsh/extensions";

// A host app: what its extensions add shows, and the regression hears of it.
const added = signal<{ label: string; picture: string } | null>(null);

Extensions.activate({ add: (tool: { label: string; picture: string }) => added.set(tool) }).then((results) =>
  host.post("activated", { results, label: added()?.label ?? "" }),
);

mount(() => (
  <View style={{ flex: 1, backgroundColor: "#ffffff", padding: 24, paddingTop: 80, gap: 16 }}>
    <Text style={{ fontSize: 20 }}>{added()?.label ?? "no extension"}</Text>
    {added() && (
      <Image
        src={added()!.picture}
        onLoad={() => host.post("image", "loaded")}
        onError={() => host.post("image", "failed")}
        style={{ width: 96, height: 96 }}
      />
    )}
  </View>
));
