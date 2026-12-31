import { fpsEnabled, mount, perfStats, setFpsEnabled, setFpsMode, Text } from "nsh";

setFpsEnabled(true);
setFpsMode("collapsed");

function shown(): string {
  const stats = perfStats();
  return `fps ${fpsEnabled()} ${stats === null ? "none" : stats.fps} ${stats === null ? "" : stats.dropped}`;
}

mount(() => <Text>{shown()}</Text>);
