import { Canvas, type CanvasRenderingContext2D, mount, Path2D, signal, Text, View } from "nsh";

/** A triangle from SVG path data, a square built by calls, both. */
const triangle = new Path2D("M0 0 L10 0 L10 10 Z");
const square = new Path2D();
square.rect(20, 20, 10, 10);
const both = new Path2D(square);
both.addPath(triangle);

/** Props spread in (merged with the canvas's own). */
const extra = { accessibilityLabel: "chart" };

function Chart() {
  let drawn: CanvasRenderingContext2D | undefined;
  const report = signal("");
  // Hit tests on the context `draw` got, after it returned.
  const hit = (e: unknown): void => {
    const cx = drawn;
    if (cx === undefined) return;
    // Under `scale(2, 2)`: the square covers 40..60.
    report.set(`hit ${cx.isPointInPath(square, 50, 50)} ${cx.isPointInPath(square, 25, 25)} ${cx.isPointInPath(50, 50)}`);
  };
  return (
    <View>
      <Canvas
        style={{ width: 100, height: 50 }}
        {...extra}
        draw={(cx, { width, height }) => {
          drawn = cx;
          cx.save();
          cx.translate(1, 2);
          const g = cx.createLinearGradient(0, 0, width, 0);
          g.addColorStop(1, "blue");
          g.addColorStop(0, "#f00");
          cx.fillStyle = g;
          cx.beginPath();
          cx.moveTo(0, 0);
          cx.lineTo(width, height);
          cx.quadraticCurveTo(5, 5, 10, 10);
          cx.bezierCurveTo(1, 2, 3, 4, 5, 6);
          cx.arc(20, 20, 5, 0, Math.PI);
          cx.roundRect(0, 0, 10, 10, [2, 3]);
          cx.closePath();
          cx.fill();
          cx.lineWidth = 3;
          cx.setLineDash([1, 2, 3]);
          const kept = `${cx.lineWidth} ${cx.getLineDash().join(",")} ${cx.fillStyle === g}`;
          cx.restore();
          cx.font = "12px sans-serif";
          cx.textAlign = "center";
          cx.textBaseline = "middle";
          cx.fillText("hi", width / 2, height / 2);
          cx.strokeStyle = "rgba(0,0,0,0.5)";
          cx.stroke(triangle);
          cx.fill(square, "evenodd");
          cx.drawImage("https://example.com/a.png", 1, 2);
          cx.scale(2, 2);
          cx.fill(both);
          const restored = `${cx.lineWidth} ${cx.getLineDash().length} ${cx.fillStyle}`;
          report.set(`${kept} | ${restored} | ${cx.measureText("hi").width}`);
        }}
      />
      <Text>{report()}</Text>
      <View onPress={hit}>
        <Text>press</Text>
      </View>
    </View>
  );
}

mount(() => <Chart />);
