// A case of the API's test suite (docs/dev/compatibility.md): how an
// image's pixels scale (`imageRendering`, CSS's `image-rendering`:
// `"auto"` or `"pixelated"`) and an image drawn as nine slices (`slice`,
// insets in the image's points as CSS's `margin` takes them), filling a
// box of any size, and a change the app makes.
import { Image, Text, View, signal } from "nsh";

const SRC = "https://example.com/sprite.png";

function PaintImageRendering() {
  const wide = signal(false);
  return (
    <View style={{ flex: 1, paddingTop: 64 }}>
      <Text>Image rendering</Text>
      <View testID="widen" onPress={() => wide.set(true)}>
        <Text>Widen</Text>
      </View>
      <Image testID="smooth" src={SRC} style={{ width: 48, height: 48 }} />
      <Image testID="pixelated" src={SRC} style={{ width: 48, height: 48, imageRendering: "pixelated" }} />
      <Image testID="auto" src={SRC} style={{ width: 48, height: 48, imageRendering: "auto" }} />
      <Image testID="frame" src={SRC} slice={4} style={{ width: 120, height: 40 }} />
      <Image testID="frame-edges" src={SRC} slice={[4, 6, 4, 6]} style={{ width: 120, height: 40 }} />
      <Image
        testID="frame-object"
        src={SRC}
        slice={{ top: 2, right: 3, bottom: 4, left: 5 }}
        style={{ width: wide() ? 200 : 120, height: 40, imageRendering: "pixelated" }}
      />
    </View>
  );
}

export default PaintImageRendering;
