// The rows of a conversation. A finished message is plain data; the one being
// written reads the run's own signals, so a word changes its text alone.
import { type Accessor, cleanup, computed, createMotion, Easing, effect, Image, type Point, reduceMotion, Text, untracked, View, type ViewRef } from "nsh";
import { alpha, Button, colors, focusRing, radius, terminal, TERMINAL_COLUMN, TERMINAL_ROW } from "../../ui";
import { ArtifactCard, CopyButton } from "./artifact";
import { IconButton, Rise, slide, Suggestion } from "./controls";
import { Glyph } from "./glyphs";
import { Mark, type Mood } from "./mark";
import { Markdown } from "./markdown";
import { SceneCard } from "./scenes";
import { Timeline } from "./steps";
import type { Assistant, Attachment, Conversation, Msg, Store, User } from "./store";

/** The side of the mark beside the newest reply. */
export const MARK = 26;

/** The streaming caret: it breathes after the last word. */
function Caret() {
  return (
    <View
      style={{ width: terminal ? 8 : 3, height: 16, marginStart: 3, borderRadius: terminal ? 0 : 2, backgroundColor: colors.accent, animationName: "pulse", animationDuration: 1100, animationIterationCount: "infinite" }}
    />
  );
}

/** A photo by its thumbnail, any file by its name. */
export function AttachmentChip(props: { attachment: Attachment; onRemove?: () => void }) {
  const kind = () => (props.attachment.name.split(".").pop() ?? "file").toUpperCase();
  return (
    <View
      style={{
        flexDirection: "row",
        alignItems: "center",
        gap: 10,
        alignSelf: "flex-start",
        minHeight: terminal ? TERMINAL_ROW : 48,
        paddingStart: 6,
        paddingEnd: props.onRemove ? 6 : 14,
        borderRadius: terminal ? 0 : radius.inset,
        borderCurve: "continuous",
        borderWidth: terminal ? 0 : 1,
        borderColor: colors.border,
        backgroundColor: colors.surface,
      }}
    >
      <If when={!terminal}>
        <View style={{ width: 36, height: 36, borderRadius: radius.control, borderCurve: "continuous", overflow: "hidden", backgroundColor: colors.inset, alignItems: "center", justifyContent: "center" }}>
          <If when={props.attachment.image} else={<Glyph name="file" size={17} tint={colors.muted} />}>
            <Image src={props.attachment.image!} style={{ width: 36, height: 36 }} />
          </If>
        </View>
      </If>
      <View style={{ flexShrink: 1, gap: 1 }}>
        <Text style={{ numberOfLines: 1, maxWidth: 200, fontSize: 13, color: colors.text }}>{props.attachment.name}</Text>
        <Text style={{ fontSize: 12, color: colors.muted, fontVariant: ["tabular-nums"] }}>
          {kind()} · {props.attachment.size}
        </Text>
      </View>
      <If when={props.onRemove}>
        <IconButton icon={{ glyph: "close" }} label="Remove the attachment" word="Remove" onPress={() => props.onRemove!()} />
      </If>
    </View>
  );
}

function UserRow(props: { m: User }) {
  return (
    <View style={{ alignItems: "flex-end", gap: 6 }}>
      <If when={props.m.attachment}>{(a) => <View style={{ alignSelf: "flex-end" }}><AttachmentChip attachment={a()} /></View>}</If>
      <If when={props.m.text}>
        <View
          style={{
            maxWidth: "82%",
            paddingHorizontal: terminal ? TERMINAL_COLUMN : 14,
            paddingVertical: terminal ? 0 : 9,
            borderRadius: terminal ? 0 : 18,
            borderCurve: "continuous",
            backgroundColor: alpha(colors.text, 0.07),
          }}
        >
          <Text style={{ userSelect: "text", fontSize: 15, lineHeight: 22, color: colors.text }}>{props.m.text}</Text>
        </View>
      </If>
      <If when={props.m.waiting}>
        <Text style={{ fontSize: 12, color: colors.muted }}>Sends when you are back online</Text>
      </If>
    </View>
  );
}

/** One quiet line; the thinking itself opens under it. */
function Thought(props: { text: string; seconds: number | null; open: boolean; onToggle: () => void }) {
  const thinking = () => props.seconds === null;
  const open = () => props.open && !thinking();
  return (
    <View style={{ gap: terminal ? 0 : 6 }}>
      <View
        onPress={() => !thinking() && props.onToggle()}
        role="button"
        accessibilityLabel={thinking() ? "Thinking" : `Thought for ${props.seconds} s`}
        accessibilityState={{ expanded: open() }}
        hoverStyle={thinking() ? undefined : { opacity: 0.75 }}
        activeStyle={{ opacity: 0.6 }}
        focusVisibleStyle={focusRing()}
        hitSlop={8}
        style={{ alignSelf: "flex-start", maxWidth: "100%", flexDirection: "row", alignItems: "center", gap: 4, borderRadius: 6, transitionProperty: "opacity", transitionDuration: 150 }}
      >
        <Text style={{ flexShrink: 1, numberOfLines: 1, fontSize: 14, lineHeight: 20, color: colors.muted, fontVariant: ["tabular-nums"] }}>
          {thinking() ? props.text.slice(-64).replace(/^\S*\s/, props.text.length > 64 ? "… " : "$&") || "Thinking" : `Thought for ${props.seconds} s`}
        </Text>
        <If when={!thinking() && !terminal}>
          <View style={{ transform: [{ rotate: open() ? "0deg" : "-90deg" }], transitionProperty: "transform", transitionDuration: 200, transitionTimingFunction: "ease-out" }}>
            <Glyph name="caret-down" size={13} tint={colors.faint} />
          </View>
        </If>
      </View>
      <If when={open()}>
        <Rise from={-4} style={{ borderLeftWidth: terminal ? 0 : 2, borderLeftColor: colors.border, paddingLeft: 12 }}>
          <Text style={{ userSelect: "text", fontSize: 14, lineHeight: 21, color: colors.muted }}>{props.text}</Text>
        </Rise>
      </If>
    </View>
  );
}

/** What went wrong in one sentence, what was said about it behind a press. */
function Trouble(props: { text: string; detail: string; open: boolean; onToggle: () => void; /** A reply can begin now. */ free: boolean; onRetry: () => void }) {
  let root: ViewRef | undefined;
  return (
    <View ref={root} style={{ gap: terminal ? 0 : 8 }}>
      <View style={{ flexDirection: "row", flexWrap: "wrap", alignItems: "center", columnGap: 10, rowGap: 6 }}>
        <Text style={{ flexShrink: 1, fontSize: 14, lineHeight: 20, color: colors.text }}>{props.text}</Text>
        <View style={{ flexDirection: "row", alignItems: "center", gap: 4 }}>
          <Button label="Retry" size="small" variant="secondary" disabled={!props.free} onPress={props.onRetry} />
          <Button
            label={props.open ? "Hide details" : "Details"}
            size="small"
            variant="ghost"
            onPress={() => {
              if (!reduceMotion()) root?.animateLayout(slide(240));
              props.onToggle();
            }}
          />
        </View>
      </View>
      <If when={props.open}>
        <Rise from={-4} style={{ paddingHorizontal: 12, paddingVertical: terminal ? 0 : 10, borderRadius: radius.control, borderCurve: "continuous", backgroundColor: colors.inset }}>
          <Text style={{ userSelect: "text", fontSize: 13, lineHeight: 19, color: colors.muted }}>{props.detail}</Text>
        </Rise>
      </If>
    </View>
  );
}

function AssistantRow(props: { store: Store; c: Conversation; m: Assistant; beside: boolean; onOpen: () => void; onMark: (at: Point) => void }) {
  const { store } = props;
  const m = () => props.m;
  const run = () => (props.c.run()?.id === m().id ? props.c.run() : null);
  /** No later reply built a version of the app: it runs in this one where nothing is beside. */
  const last = () => props.c.messages().findLast((x) => x.kind === "assistant" && !!x.version)?.id === m().id;
  const latest = () => props.c.messages().at(-1)?.id === m().id;
  const steps = () => (run()?.steps().length ? run()!.steps() : m().steps);
  const md = () => run()?.md() ?? m().md;
  const thought = () => {
    const r = run();
    if (r?.thought()) return { text: r.thought(), seconds: r.thoughtFor(), open: m().thought?.open ?? false };
    return m().thought ?? null;
  };
  const mood = (): Mood => {
    const r = run();
    if (r) return r.md() && r.doing() === "Writing" ? "writing" : "thinking";
    return m().status === "error" ? "error" : "idle";
  };
  const measured = () => {
    const f = m().measured;
    // Stopped before its first word, there is nothing to count.
    if (!f || (!f.words && !f.lines)) return "";
    const count = (n: number, one: string) => `${n} ${one}${n === 1 ? "" : "s"}`;
    return `${f.lines ? `${count(f.lines, "line")} of code and ` : ""}${count(f.words, "word")} in ${f.seconds} s`;
  };
  const rate = (rating: "up" | "down") => store.setMessage(m().id, (x) => ({ ...x, rating: x.rating === rating ? undefined : rating }));
  const card = () => (m().version || (run() && props.c.artifact()?.writing() && !props.beside) ? props.c.artifact() : null);
  /** Actions and follow-ups come in one after the other as a reply ends here, not as a row scrolls back. */
  const sawIt = () => store.watched.has(m().id);
  effect(() => {
    const id = m().id;
    if (run()) store.watched.add(id);
  });
  // The row goes on to another message, or away: this one is no news in it again.
  const shown = computed(() => m().id);
  effect(() => {
    const id = shown();
    cleanup(() => store.watched.delete(id));
  });
  // A part that joins the reply moves the mark under it, instead of it being somewhere else at once.
  let root: ViewRef | undefined;
  const parts = computed(() => `${!!thought()}${steps().length}${!!card()}${!!m().card}${!!md()}${!!run()}`);
  let had = untracked(parts);
  effect(() => {
    const now = parts();
    if (now !== had && sawIt() && !reduceMotion() && !terminal) root?.animateLayout(slide(260));
    had = now;
  });
  return (
    <View ref={root} style={{ gap: terminal ? TERMINAL_ROW : 14 }}>
      <If when={thought()}>
        <Thought
          text={thought()!.text}
          seconds={thought()!.seconds}
          open={thought()!.open}
          onToggle={() => !run() && store.setMessage(m().id, (x) => ({ ...x, thought: x.thought && { ...x.thought, open: !x.thought.open } }))}
        />
      </If>
      <If when={steps().length}>
        <Timeline steps={steps()} live={!!run()} />
      </If>
      <If when={card()}>{(a) => <ArtifactCard store={store} artifact={a()} message={m()} last={last()} live={!!run()} beside={props.beside} onOpen={props.onOpen} />}</If>
      <If when={m().card}>{(scene) => <SceneCard card={scene()} />}</If>
      <If when={md()}>
        <Markdown cites={m().card?.kind === "docs"} md={md()} id={m().id} streaming={!!run()} caret={run() ? <Caret /> : undefined} />
      </If>
      <If when={run() ? undefined : m().error}>{(e) => <Trouble text={e().text} detail={e().detail} open={!!e().open} onToggle={() => store.setMessage(m().id, (x) => ({ ...x, error: x.error && { ...x.error, open: !x.error.open } }))} free={store.free(props.c)} onRetry={() => store.retry(m())} />}</If>
      <If when={!run() && m().status === "stopped"}>
        <Text style={{ fontSize: 13, color: colors.muted }}>You stopped this reply.</Text>
      </If>
      <If when={!run() && m().status !== "error" && m().status !== "writing"}>
        <Rise still={!sawIt()} style={{ flexDirection: "row", alignItems: "center", marginLeft: terminal ? 0 : -7, marginTop: terminal ? 0 : -8, gap: 0 }}>
          <CopyButton label="Copy" text={() => m().md} />
          <IconButton icon={{ glyph: "regenerate" }} label="Regenerate" word="Again" disabled={!store.free(props.c)} onPress={() => store.regenerate(m())} />
          <IconButton icon={{ glyph: "thumb-up" }} label="Good reply" word="Good" lively on={m().rating === "up"} onPress={() => rate("up")} />
          <IconButton icon={{ glyph: "thumb-down" }} label="Bad reply" word="Bad" on={m().rating === "down"} tone="neutral" onPress={() => rate("down")} />
        </Rise>
      </If>
      <If when={latest()}>
        <View style={{ flexDirection: "row", alignItems: "center", gap: 10, minHeight: terminal ? 0 : 30 }}>
          <Mark size={MARK} mood={store.flying() ? "idle" : mood()} hidden={store.flying()} onPlace={props.onMark} />
          <If when={run() && !md() && !thought() && !steps().length}>
            <Text style={{ fontSize: 14, color: colors.muted, opacity: store.flying() ? 0 : 1, transitionProperty: "opacity", transitionDuration: 160, transitionDelay: 240 }}>{run()!.doing()}</Text>
          </If>
          <If when={!run() && measured()}>
            <Text style={{ fontSize: 12, color: colors.muted, fontVariant: ["tabular-nums"] }}>{measured()}</Text>
          </If>
        </View>
      </If>
      <If when={latest() && !run() && m().status === "done" && !!m().version && store.followUps().length > 0}>
        <View style={{ flexDirection: "row", flexWrap: "wrap", gap: terminal ? TERMINAL_COLUMN * 2 : 8 }}>
          <Each of={store.followUps()}>
            {(text, i) => (
              <Rise index={i() + 2} still={!sawIt()}>
                <Suggestion label={text()} onPress={() => store.say(props.c, { text: text() })} />
              </Rise>
            )}
          </Each>
        </View>
      </If>
    </View>
  );
}

/** A row of the list. It is reused for other messages, so what it plays belongs to the message it shows. */
export function MessageRow(props: { store: Store; c: Conversation; item: Accessor<Msg>; beside: boolean; onOpen: () => void; onMark: (at: Point) => void }) {
  const m = createMotion();
  let shown = "";
  effect(() => {
    const id = props.item().id;
    if (id === shown) return;
    shown = id;
    if (props.store.arriving.delete(id)) m.play({ duration: 280, easing: Easing.out(Easing.cubic), keyframes: { opacity: [0, 1], translateY: [props.item().kind === "user" ? 8 : 4, 0] } });
    else m.reset();
  });
  const user = () => (props.item().kind === "user" ? (props.item() as User) : null);
  const assistant = () => (props.item().kind === "assistant" ? (props.item() as Assistant) : null);
  return (
    <View style={{ width: "100%", maxWidth: 720, alignSelf: "center", paddingHorizontal: terminal ? TERMINAL_COLUMN : 20, paddingBottom: terminal ? TERMINAL_ROW : 26, ...m.style }}>
      <If when={user()}>{(x) => <UserRow m={x()} />}</If>
      <If when={assistant()}>{(x) => <AssistantRow store={props.store} c={props.c} m={x()} beside={props.beside} onOpen={props.onOpen} onMark={props.onMark} />}</If>
    </View>
  );
}

