import { Canvas, Image, signal, Text, View } from "nsh";
import { photoUrl } from "../../../../nsh-gallery-ui/photos";
import { colors, follow, motion, radius, terminal, TERMINAL_COLUMN, TERMINAL_ROW } from "../../../ui";
import { type PhotoCard, SPOTS } from "../cards";
import { Rise, Suggestion } from "../controls";
import { Frame } from "./Frame";

/** The photo with what is in it to point at: a press on a name, or on the thing itself, moves the frame there. */
export function PhotoNotes(props: { card: PhotoCard }) {
  const { card } = props;
  const width = signal(0);
  const height = () => (width() * 2) / 3;
  const spot = () => (card.spot() === null ? null : SPOTS[card.spot()!]);
  /** The frame rests around the whole photo. */
  const box = () => {
    const s = spot();
    return s ? { x: s.x * width(), y: s.y * height(), w: s.w * width(), h: s.h * height() } : { x: 0, y: 0, w: width(), h: height() };
  };
  const x = follow(() => box().x, motion.settle);
  const y = follow(() => box().y, motion.settle);
  const w = follow(() => box().w, motion.settle);
  const h = follow(() => box().h, motion.settle);
  const pick = (i: number) => card.spot.set(card.spot() === i ? null : i);
  return (
    <Frame title="In the photo" note={terminal ? "Choose a part" : "Choose a part, here or on the photo"} fresh={card.fresh}>
      <View
        onLayout={(e) => width.set(e.bounds.size.width)}
        style={{ ...(terminal ? { width: 42 * TERMINAL_COLUMN, maxWidth: "100%", height: 14 * TERMINAL_ROW } : { width: "100%", aspectRatio: 1.5 }), borderRadius: terminal ? 0 : radius.control, borderCurve: "continuous", overflow: "hidden", backgroundColor: colors.inset }}
      >
        <Image src={photoUrl("booster")} accessibilityLabel="A light trail arcs over a rocket booster at night" style={{ width: "100%", height: "100%" }} />
        <If when={!terminal && width() > 0}>
          {/* What is around the frame goes darker: four sides that follow it. */}
          <Canvas
            draw={(cx, { width, height }) => {
              cx.fillStyle = "rgba(0, 0, 0, 0.5)";
              cx.fillRect(0, 0, width, y);
              cx.fillRect(0, y.add(h), width, height);
              cx.fillRect(0, y, x, h);
              cx.fillRect(x.add(w), y, width, h);
              cx.strokeStyle = "#ffffff";
              cx.lineWidth = 2;
              cx.strokeRect(x, y, w, h);
            }}
            style={{ position: "absolute", left: 0, right: 0, top: 0, bottom: 0, opacity: spot() ? 1 : 0, pointerEvents: "none", transitionProperty: "opacity", transitionDuration: 200 }}
          />
          {/* The smaller things over the larger ones, so each can be pressed. For a pointer or a finger only: the names under the photo do the same. */}
          <View accessibilityElementsHidden importantForAccessibility="no-hide-descendants" style={{ position: "absolute", left: 0, right: 0, top: 0, bottom: 0, pointerEvents: "box-none" }}>
            <Each of={[1, 0, 3, 2, 4]}>
              {(i) => {
                const s = SPOTS[i()];
                return <View testID={`spot-${i()}`} focusable={false} accessible={false} onPress={() => pick(i())} style={{ position: "absolute", left: `${s.x * 100}%`, top: `${s.y * 100}%`, width: `${s.w * 100}%`, height: `${s.h * 100}%` }} />;
              }}
            </Each>
          </View>
        </If>
      </View>
      <View style={{ flexDirection: "row", flexWrap: "wrap", gap: terminal ? 0 : 8 }}>
        <Each of={SPOTS}>{(s, i) => <Suggestion label={s().name} on={card.spot() === i()} onPress={() => pick(i())} />}</Each>
      </View>
      <Each of={spot() ? [spot()!] : []} key={(s) => s.name}>
        {(s) => (
          <Rise from={4}>
            <Text style={{ userSelect: "text", fontSize: 14, lineHeight: 21, color: colors.text }}>{s().says}</Text>
          </Rise>
        )}
      </Each>
    </Frame>
  );
}
