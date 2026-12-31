// The app a conversation built: running, as source, and version by version.
// One body, shown in the panel beside the conversation or in a sheet over it;
// and the card that stands for it in the reply.
import { cleanup, Clipboard, computed, effect, type JSX, platform, Scroll, signal, Text, token, untracked, View, windowSize } from "nsh";
import { Editor, type EditorRef } from "nsh/base";
import { Button, colors, finish, focusRing, follow, IconTile, mono, motion, radius, Segmented, terminal, TERMINAL_ROW } from "../../ui";
import { IconButton, Rise, SETTLE } from "./controls";
import { Progress } from "./mark";
import type { Artifact, Assistant, Store, Version } from "./store";
import { FocusTimer } from "./timer";

const tabs = [
  { value: "preview", label: "Preview" },
  { value: "code", label: "Code" },
] as const;

/** A copy button that says so for a moment. */
export function CopyButton(props: { label: string; text: () => string }) {
  const copied = signal(false);
  let timer: number | undefined;
  cleanup(() => clearTimeout(timer));
  return (
    <IconButton
      icon={copied() ? { glyph: "check" } : { glyph: "copy" }}
      label={props.label}
      word="Copy"
      on={copied()}
      onPress={() => {
        Clipboard.writeText(props.text());
        copied.set(true);
        clearTimeout(timer);
        timer = setTimeout(() => copied.set(false), 1600);
      }}
    />
  );
}

/** Views of one app, made anew for another: what they keep and animate is that app's. */
function Per(props: { artifact: Artifact; children: (a: Artifact) => JSX.Element }) {
  return (
    <Each of={[props.artifact]} key={(a) => a.id}>
      {(a) => props.children(untracked(a))}
    </Each>
  );
}

/** The source: as it is written, then the shown version's, the lines that version changed marked. */
function Source(props: { artifact: Artifact }) {
  const a = props.artifact;
  let editor: EditorRef | undefined;
  const shown = computed(() => a.writing() ?? a.versions().find((v) => v.number === a.shown()) ?? { code: "", added: [] });
  effect(() => {
    const { code, added } = shown();
    if (added.length) editor?.scrollToLine(added[added.length - 1]);
    else if (a.writing()) editor?.scrollToLine(code.split("\n").length - 1);
    else editor?.scrollToLine(0);
  });
  return (
    <Editor
      ref={(r) => (editor = r)}
      value={shown().code}
      language="tsx"
      readOnly
      folding={false}
      activeLine={false}
      scrollBeyondLastLine={false}
      fontSize={12}
      lineHeight={18}
      accessibilityLabel="FocusTimer.tsx"
      decorations={shown().added.map((line) => ({
        range: { start: { line, column: 0 }, end: { line, column: shown().code.split("\n")[line]?.length ?? 0 } },
        lineStyle: { backgroundColor: token("hue-green-tint") },
        gutter: { style: { backgroundColor: colors.accent } },
      }))}
      style={{ flex: 1, backgroundColor: "transparent" }}
    />
  );
}

const ROW = terminal ? TERMINAL_ROW : platform.desktop ? 34 : 44;

/** The versions, the newest first; one is running, and an earlier one can be made the newest again. */
function Versions(props: { store: Store; artifact: Artifact }) {
  const a = props.artifact;
  const newest = computed(() => [...a.versions()].reverse());
  const at = () => Math.max(0, newest().findIndex((v) => v.number === a.shown()));
  const y = follow(() => at() * ROW, motion.move);
  return (
    <Scroll style={{ maxHeight: ROW * 4 + 8, flexGrow: 0 }} fadingEdgeLength={terminal ? 0 : 12}>
      <View>
        <If when={!terminal}>
          <View style={{ position: "absolute", left: 0, right: 0, top: 0, height: ROW, borderRadius: radius.control, backgroundColor: token("accent"), translate: [0, y] }} />
        </If>
        <Each of={newest()} key={(v) => v.number}>
          {(v, i) => (
            <Rise still={i() !== 0 || a.versions().length === 1}>
              <View
                onPress={() => props.store.show(a, v().number)}
                role="button"
                accessibilityLabel={`Version ${v().number}: ${v().name}`}
                accessibilityState={{ selected: a.shown() === v().number }}
                hoverStyle={a.shown() === v().number ? undefined : { backgroundColor: token("hover") }}
                activeStyle={{ opacity: 0.7 }}
                focusVisibleStyle={focusRing(-2)}
                style={{ height: ROW, flexDirection: "row", alignItems: "center", gap: 10, paddingHorizontal: 10, borderRadius: radius.control, transitionProperty: "opacity", transitionDuration: 150 }}
              >
                <Text style={{ width: 22, fontSize: 12, fontVariant: ["tabular-nums"], color: a.shown() === v().number ? colors.text : colors.muted }}>v{v().number}</Text>
                <Text style={{ flex: 1, numberOfLines: 1, fontSize: 13, color: a.shown() === v().number ? colors.text : colors.muted }}>{v().name}</Text>
                <If when={a.shown() === v().number && i() > 0 && !a.writing()}>
                  <Button label="Restore" accessibilityLabel={`Restore version ${v().number}`} size="small" variant="secondary" onPress={() => props.store.restore(a, v())} />
                </If>
              </View>
            </Rise>
          )}
        </Each>
      </View>
    </Scroll>
  );
}

/** Preview or code, and the versions under them. */
export function ArtifactBody(props: { store: Store; artifact: Artifact; onClose: () => void; sheet?: boolean }) {
  return <Per artifact={props.artifact}>{(a) => <Body store={props.store} artifact={a} onClose={props.onClose} sheet={props.sheet} />}</Per>;
}

function Body(props: { store: Store; artifact: Artifact; onClose: () => void; sheet?: boolean }) {
  const a = props.artifact;
  const code = () => (a.writing() ?? a.versions().find((v) => v.number === a.shown()))?.code ?? "";
  // The app as it stands goes on running while its next version is written.
  const has = () => a.versions().length > 0;
  return (
    <View style={{ flex: props.sheet ? undefined : 1, height: props.sheet ? Math.min(620, windowSize().height * 0.78) : undefined }}>
      <View style={{ height: terminal ? TERMINAL_ROW : 44, flexDirection: "row", alignItems: "center", gap: 6, paddingStart: props.sheet ? 0 : 14, paddingEnd: props.sheet ? 0 : 10 }}>
        <Text style={{ numberOfLines: 1, flex: 1, fontSize: 14, fontWeight: "600", color: colors.text }}>Focus timer</Text>
        <View>
          <Segmented size="small" options={tabs} value={a.tab()} onChange={(v) => a.tab.set(v)} />
        </View>
        <CopyButton label="Copy the source" text={code} />
        <IconButton icon={{ glyph: "close" }} label="Close the app" word="Close" onPress={props.onClose} />
      </View>
      <View style={{ flex: 1, marginHorizontal: props.sheet ? 0 : 12, borderRadius: radius.inset, borderCurve: "continuous", borderWidth: 1, borderColor: colors.border, backgroundColor: colors.surface, overflow: "hidden" }}>
        <If when={a.tab() === "preview"} else={<Source artifact={a} />}>
          <If when={has()} else={
              <View style={{ margin: "auto", alignItems: "center", gap: 10 }}>
                <Progress />
                <Text style={{ fontSize: 13, color: colors.muted }}>It runs here once it is written.</Text>
              </View>
            }>
            <Scroll style={{ flex: 1 }} contentStyle={{ flexGrow: 1, justifyContent: "center", padding: 24 }}>
              <FocusTimer timer={a.timer} />
            </Scroll>
          </If>
        </If>
      </View>
      <View style={{ paddingHorizontal: props.sheet ? 0 : 12, paddingVertical: terminal ? 0 : 10 }}>
        <If when={has()} else={<View style={{ height: ROW }} />}>
          <Versions store={props.store} artifact={a} />
        </If>
      </View>
    </View>
  );
}

/** The last lines of the source as it is written, where no panel shows it. */
function Tail(props: { code: string }) {
  const LINES = 7;
  return (
    <View style={{ height: LINES * 17 + 20, paddingHorizontal: 14, paddingVertical: 10, overflow: "hidden", justifyContent: "flex-end" }}>
      <Each of={props.code.split("\n").slice(-LINES)}>{(line) => <Text style={{ numberOfLines: 1, height: 17, fontFamily: mono, fontSize: 11.5, lineHeight: 17, color: colors.muted }}>{line()}</Text>}</Each>
    </View>
  );
}

/** The app in the reply that built it: a line that opens it, and where nothing is beside the conversation the app itself. */
type CardProps = { store: Store; artifact: Artifact; message: Assistant; /** No later reply built a version. */ last: boolean; live: boolean; beside: boolean; onOpen: () => void };
export function ArtifactCard(props: CardProps) {
  return <Per artifact={props.artifact}>{(a) => <Card store={props.store} artifact={a} message={props.message} last={props.last} live={props.live} beside={props.beside} onOpen={props.onOpen} />}</Per>;
}

function Card(props: CardProps) {
  const a = props.artifact;
  // By the replies, not by the newest version: one restored has no reply of its own.
  const inline = () => !props.beside && (props.last || (props.live && !props.message.version));
  /** The app itself says which version runs; a line on its own stands for the one its reply built. */
  const version = (): Version | undefined => a.versions().find((v) => v.number === (inline() && props.message.version ? a.shown() : props.message.version));
  const isOpen = () => props.beside && a.open() && a.shown() === props.message.version;
  return (
    <Rise
      still={!props.live}
      style={{
        maxWidth: props.beside ? 380 : undefined,
        borderRadius: radius.inset,
        borderCurve: "continuous",
        borderWidth: 1,
        borderColor: colors.border,
        backgroundColor: colors.surface,
        ...finish.card,
        overflow: "hidden",
      }}
    >
      <View
        onPress={() => {
          if (props.message.version && !inline()) props.store.show(a, props.message.version);
          props.onOpen();
        }}
        role="button"
        accessibilityLabel={version() ? `Open version ${version()!.number}` : "Open the app"}
        accessibilityState={{ selected: isOpen() }}
        hoverStyle={{ backgroundColor: token("hover") }}
        activeStyle={{ opacity: 0.7 }}
        focusVisibleStyle={focusRing(-3)}
        style={{ minHeight: terminal ? TERMINAL_ROW : 52, flexDirection: "row", alignItems: "center", gap: 12, paddingHorizontal: terminal ? 8 : 12, borderRadius: radius.inset, transitionProperty: "opacity", transitionDuration: 150 }}
      >
        <IconTile name="clock" size={30} tint={colors.muted} />
        <View style={{ flex: 1, gap: 1 }}>
          <Text style={{ fontSize: 14, fontWeight: "600", color: colors.text }}>Focus timer</Text>
          <Text style={{ numberOfLines: 1, fontSize: 12, color: colors.muted, fontVariant: ["tabular-nums"] }}>{version() ? `Version ${version()!.number} · ${version()!.name}` : "Being written"}</Text>
        </View>
        <Text style={{ fontSize: 13, color: isOpen() ? colors.muted : colors.text }}>{isOpen() ? "Shown" : inline() ? "Expand" : "Show"}</Text>
      </View>
      <If when={inline()}>
        <View style={{ borderTopWidth: terminal ? 0 : 1, borderTopColor: colors.line, padding: a.writing() && !a.versions().length ? 0 : 20, transitionProperty: "opacity", transitionDuration: 240, transitionTimingFunction: SETTLE }}>
          <If when={a.versions().length} else={<Tail code={a.writing()?.code ?? ""} />}>
            <FocusTimer timer={a.timer} />
          </If>
        </View>
      </If>
    </Rise>
  );
}
