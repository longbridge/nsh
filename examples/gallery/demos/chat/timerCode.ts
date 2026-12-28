// The source of the focus timer the assistant writes, version by version.
// `timer.tsx` runs the same timer in the reply: the state and the views are
// these, switched on by the same features. It adds what one app that stands
// for every version needs, the switching and its motion.

/** What a follow-up adds to the timer. They stack, in any order. */
export type Feature = "break" | "calm" | "sessions";

/** The timer's source with `features`. */
export function timerCode(features: readonly Feature[]): string {
  const has = (f: Feature) => features.includes(f);
  const tint = has("calm") ? "chart-2" : "primary";
  const lines: (string | false | (string | false)[])[] = [
    `import { Canvas, cleanup, createAnimatedValue, Easing, signal, Text, token, View } from "nsh";`,
    ``,
    `const MINUTES = [5, 15, 25];`,
    has("break") && `const BREAK = 5;`,
    has("sessions") && `const GOAL = [1, 2, 3, 4];`,
    ``,
    `export function createTimer() {`,
    `  const minutes = signal(25);`,
    `  const left = signal(25 * 60);`,
    `  const running = signal(false);`,
    has("break") && `  const resting = signal(false);`,
    has("sessions") && `  const sessions = signal(0);`,
    `  const ring = createAnimatedValue(1);`,
    `  let end = 0;`,
    `  let tick: number | undefined;`,
    ``,
    has("break") ? `  const total = () => (resting() ? BREAK : minutes()) * 60;` : `  const total = () => minutes() * 60;`,
    `  const pause = () => {`,
    `    clearInterval(tick);`,
    `    ring.stop();`,
    `    running.set(false);`,
    `  };`,
    `  const reset = () => {`,
    `    pause();`,
    `    left.set(total());`,
    `    ring.timing(1, { duration: 240 });`,
    `  };`,
    has("break") && [`  const rest = (on: boolean) => {`, `    resting.set(on);`, `    reset();`, `  };`],
    `  const finish = () => {`,
    has("sessions") && (has("break") ? `    if (!resting()) sessions.update((n) => n + 1);` : `    sessions.update((n) => n + 1);`),
    has("break") ? `    rest(!resting());` : `    reset();`,
    `  };`,
    `  const start = () => {`,
    `    end = Date.now() + left() * 1000;`,
    `    running.set(true);`,
    `    // The ring empties natively; JS only counts the seconds.`,
    `    ring.timing(0, { duration: left() * 1000, easing: Easing.linear });`,
    `    tick = setInterval(() => {`,
    `      left.set(Math.max(0, Math.ceil((end - Date.now()) / 1000)));`,
    `      if (left() === 0) finish();`,
    `    }, 250);`,
    `  };`,
    `  const choose = (value: number) => {`,
    `    minutes.set(value);`,
    has("break") ? `    rest(false);` : `    reset();`,
    `  };`,
    `  cleanup(pause);`,
    `  return { ${["minutes", "left", "running", has("break") && "resting", has("sessions") && "sessions", "ring", "start", "pause", "reset", has("break") && "rest", "choose"].filter(Boolean).join(", ")} };`,
    `}`,
    ``,
    `function Pill(props: { label: string; on?: boolean; onPress: () => void }) {`,
    `  return (`,
    `    <View`,
    `      onPress={props.onPress}`,
    `      role="button"`,
    `      accessibilityState={{ selected: props.on }}`,
    `      class={\`rounded-full px-3.5 py-2 transition duration-200 active:scale-[0.97] focus-visible:outline-2 focus-visible:outline-ring \${props.on ? "bg-accent" : "hover:bg-accent/50"}\`}`,
    `    >`,
    `      <Text class={\`text-sm tabular-nums \${props.on ? "text-foreground" : "text-muted-foreground"}\`}>{props.label}</Text>`,
    `    </View>`,
    `  );`,
    `}`,
    ``,
    `export function FocusTimer(props: { timer: ReturnType<typeof createTimer> }) {`,
    `  const t = props.timer;`,
    `  const clock = () => \`\${Math.floor(t.left() / 60)}:\${String(t.left() % 60).padStart(2, "0")}\`;`,
    `  const sweep = t.ring.interpolate({ inputRange: [0, 1], outputRange: [-Math.PI / 2, Math.PI * 1.5] });`,
    `  return (`,
    `    <View class="w-full max-w-80 items-center gap-5 self-center">`,
    has("break") && [
      `      <View class="flex-row gap-1">`,
      `        <Pill label="Focus" on={!t.resting()} onPress={() => t.rest(false)} />`,
      `        <Pill label="Break" on={t.resting()} onPress={() => t.rest(true)} />`,
      `      </View>`,
    ],
    `      <View class="size-48 items-center justify-center">`,
    `        <Canvas`,
    `          class="absolute inset-0"`,
    `          draw={(cx, { width }) => {`,
    `            const r = width / 2;`,
    `            cx.lineWidth = 10;`,
    `            cx.lineCap = "round";`,
    `            cx.strokeStyle = token("accent");`,
    `            cx.beginPath();`,
    `            cx.arc(r, r, r - 5, 0, Math.PI * 2);`,
    `            cx.stroke();`,
    `            cx.strokeStyle = token("${tint}");`,
    `            cx.beginPath();`,
    `            cx.arc(r, r, r - 5, -Math.PI / 2, sweep);`,
    `            cx.stroke();`,
    `          }}`,
    `        />`,
    `        <Text class="text-5xl font-semibold tabular-nums text-foreground">{clock()}</Text>`,
    `      </View>`,
    `      <View class="flex-row gap-1">`,
    `        <Each of={MINUTES}>`,
    `          {(value) => <Pill label={\`\${value()} min\`} on={t.minutes() === value()} onPress={() => t.choose(value())} />}`,
    `        </Each>`,
    `      </View>`,
    `      <View class="flex-row items-center gap-2">`,
    `        <View`,
    `          onPress={() => (t.running() ? t.pause() : t.start())}`,
    `          role="button"`,
    `          class="w-32 items-center rounded-full bg-${tint} py-2 transition duration-200 hover:opacity-90 active:scale-[0.97] focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring"`,
    `        >`,
    `          <Text class="text-base font-medium text-primary-foreground">{t.running() ? "Pause" : "Start"}</Text>`,
    `        </View>`,
    `        <Pill label="Reset" onPress={t.reset} />`,
    `      </View>`,
    has("sessions") && [
      `      <View class="w-full flex-row items-center gap-2 border-t border-border pt-4">`,
      `        <Text class="flex-1 text-sm text-muted-foreground">Today</Text>`,
      `        <Each of={GOAL}>`,
      `          {(n) => <View class={\`size-2.5 rounded-full transition-colors duration-300 \${t.sessions() >= n() ? "bg-${tint}" : "bg-accent"}\`} />}`,
      `        </Each>`,
      `        <Text class="pl-1 text-sm tabular-nums text-foreground">{t.sessions()} done</Text>`,
      `      </View>`,
    ],
    `    </View>`,
    `  );`,
    `}`,
  ];
  return lines
    .flat()
    .filter((line) => line !== false)
    .join("\n");
}

/** A line of a change: kept, added or removed. */
type Op = { kind: "keep" | "add" | "drop"; line: string };

/** The line changes from `before` to `after` (their longest common subsequence). */
export function changes(before: string, after: string): Op[] {
  const a = before.split("\n");
  const b = after.split("\n");
  const common = Array.from({ length: a.length + 1 }, () => new Uint16Array(b.length + 1));
  for (let i = a.length - 1; i >= 0; i--) {
    for (let j = b.length - 1; j >= 0; j--) {
      common[i][j] = a[i] === b[j] ? common[i + 1][j + 1] + 1 : Math.max(common[i + 1][j], common[i][j + 1]);
    }
  }
  const ops: Op[] = [];
  let i = 0;
  let j = 0;
  while (i < a.length || j < b.length) {
    if (i < a.length && j < b.length && a[i] === b[j]) {
      ops.push({ kind: "keep", line: a[i++] });
      j++;
    } else if (i < a.length && (j === b.length || common[i + 1][j] >= common[i][j + 1])) ops.push({ kind: "drop", line: a[i++] });
    else ops.push({ kind: "add", line: b[j++] });
  }
  return ops;
}

/** The text with the first `count` ops made, and the numbers (from 0) of the lines they added. */
export function applied(ops: Op[], count: number): { code: string; added: number[] } {
  const lines: string[] = [];
  const added: number[] = [];
  ops.forEach((op, i) => {
    if (op.kind === "keep") lines.push(op.line);
    else if (op.kind === "add" && i < count) {
      added.push(lines.length);
      lines.push(op.line);
    } else if (op.kind === "drop" && i >= count) lines.push(op.line);
  });
  return { code: lines.join("\n"), added };
}
