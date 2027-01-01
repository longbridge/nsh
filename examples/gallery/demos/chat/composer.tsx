// Where the user writes: the text, what goes with it, whose answer it is and
// one button that sends or stops. While a reply is written its state shows
// at the top, and what is sent meanwhile waits there for its turn.
import { announce, computed, effect, type InputRef, keymap, linkedSignal, Picker, platform, type Point, reduceMotion, Scroll, type ScrollRef, signal, Text, token, untracked, View, type ViewRef } from "nsh";
import { Input, Menu, MenuItem } from "nsh/base";
import { LucideIcon } from "../../icons";
import { alpha, colors, finish, focusRing, follow, menuIndicator, menuItemGlyph, menuItemLabel, menuItemLook, MenuMark, menuItemSize, menuPopup, motion, popupSurface, Spinner, terminal, TERMINAL_COLUMN, TERMINAL_ROW, Tip } from "../../ui";
import { give, IconButton, Rise, slide, Swap } from "./controls";
import { Glyph } from "./glyphs";
import { AttachmentChip } from "./rows";
import { scenarios } from "./scripts";
import type { Model, Store } from "./store";

const pointer = platform.desktop;
const COMMAND = terminal ? TERMINAL_ROW : pointer ? 34 : 46;

const models: { value: Model; label: string; note: string }[] = [
  { value: "NSH", label: "NSH", note: "Scripted demo" },
  { value: "Claude", label: "Claude (local CLI)", note: "Your own sign-in" },
  { value: "Codex", label: "Codex (local CLI)", note: "Your own sign-in" },
];

const sizeOf = (bytes: number) => (bytes < 1024 * 1024 ? `${Math.max(1, Math.round(bytes / 1024))} KB` : `${(bytes / 1024 / 1024).toFixed(1)} MB`);

/** The commands the draft of the conversation names, and whether their list is open. */
export function createCommands(store: Store) {
  const dismissed = signal(false);
  const matches = computed(() => {
    const draft = store.current().draft();
    if (!/^\/\S*$/.test(draft)) return [];
    const typed = draft.slice(1).toLowerCase();
    return scenarios.filter((s) => s.command.startsWith(typed));
  });
  return { matches, dismissed, listing: () => matches().length > 0 && !dismissed() };
}

/** `below`: the command list opens under the box, where the empty state has its room. */
export function Composer(props: { store: Store; commands: ReturnType<typeof createCommands>; slim: boolean; below: boolean; /** The height there is for the command list. */ room: number; /** Where the text being written has its caret; `null` with no text. */ onCaret: (at: Point | null) => void }) {
  const { store } = props;
  const c = store.current;
  const run = () => c().run();
  const height = signal(20);
  let input: InputRef | undefined;
  let box: ViewRef | undefined;

  // --- Commands -----------------------------------------------------------

  const { matches: commands, dismissed, listing } = props.commands;
  /** The chosen one: the first again whenever the list changes. */
  const at = linkedSignal(() => {
    commands();
    return 0;
  });
  /** All of them where they fit; else a half one at the end says there are more. */
  const listed = () => {
    const fits = Math.max(1, Math.floor((props.room - 24) / COMMAND - 0.5) + 0.5);
    return Math.min(commands().length, terminal ? Math.floor(fits) : fits) * COMMAND;
  };
  let scroller: ScrollRef | undefined;
  /** Brings the chosen one into view when the arrows go past the edge. */
  let top = 0;
  const reveal = (i: number) => {
    const y = i * COMMAND;
    if (y < top) scroller?.scrollTo({ y, animated: false });
    else if (y + COMMAND > top + untracked(listed)) scroller?.scrollTo({ y: y + COMMAND - untracked(listed), animated: false });
  };
  const commandY = follow(() => at() * COMMAND, motion.move);
  effect(() => {
    commands();
    top = 0;
    scroller?.scrollTo({ y: 0, animated: false });
  });
  const choose = (index: number) => {
    const s = commands()[index];
    c().draft.set("");
    input?.commitComposition();
    store.play(s.id);
  };
  // While the list is open the arrows walk it instead of the caret.
  effect(() => {
    if (!listing()) return;
    const step = (by: number) => {
      at.set((untracked(at) + by + untracked(commands).length) % untracked(commands).length);
      reveal(untracked(at));
    };
    const always = { when: "always", overFocused: true, repeat: true } as const;
    const off = [
      keymap.bind("down", () => step(1), always),
      keymap.bind("up", () => step(-1), always),
      keymap.bind("tab", () => choose(untracked(at)), always),
      keymap.bind("escape", () => dismissed.set(true), always),
    ];
    return () => off.forEach((f) => f());
  });

  const send = () => {
    if (listing()) return choose(at());
    store.send();
    // What an input method still composes went out with the message.
    input?.commitComposition();
  };

  // --- Attachments --------------------------------------------------------

  const photo = async () => {
    const to = c();
    const [picked] = await Picker.pickImages({ maxDimension: 2048, quality: 0.85 });
    if (picked) store.attach(to, { image: URL.createObjectURL(picked.file), name: picked.file.name, size: sizeOf(picked.file.size) });
  };
  const file = async () => {
    const to = c();
    const [picked] = await Picker.pickFiles();
    if (picked?.file) store.attach(to, { name: picked.file.name, size: sizeOf(picked.file.size) });
  };

  // The box grows by a tray or a chip in one move, its text staying put.
  const shape = () => `${!!run()}${c().offline()}${c().queue().length}${!!c().attachment()}${!!c().attachment() && store.model() !== "NSH"}`;
  let shown = untracked(shape);
  effect(() => {
    const next = shape();
    if (next !== shown && !reduceMotion() && !terminal) box?.animateLayout(slide(240));
    shown = next;
  });

  const ready = () => !!c().draft().trim() || !!c().attachment();
  const stops = () => !!run() && !ready();
  const step = () => {
    const steps = run()?.steps() ?? [];
    const i = steps.findIndex((s) => s.state === "running");
    return i < 0 ? "" : `${i + 1} of ${steps.length}`;
  };
  const model = () => models.find((m) => m.value === store.model())!;

  // A screen reader hears where the reply is as that changes, never its words or seconds.
  const phase = computed(() => {
    const doing = run()?.doing();
    if (doing) return doing;
    if (c().offline()) return "Offline. Your message sends when you are back.";
    const last = c().messages().at(-1);
    if (last?.kind !== "assistant") return "";
    return last.status === "error" ? (last.error?.text ?? "") : last.status === "stopped" ? "Reply stopped" : "Reply finished";
  });
  let heard = { c: untracked(c), phase: untracked(phase) };
  const spoken = signal("");
  effect(() => {
    const now = { c: c(), phase: phase() };
    // Another conversation is no news of a reply.
    const news = now.c === heard.c && now.phase !== heard.phase;
    heard = now;
    if (!news || !now.phase) return;
    if (platform.os === "ios" || platform.os === "linux") announce(now.phase);
    else untracked(() => spoken.set(now.phase));
  });

  const tray = () => (
    <Rise index={2} from={0} style={{ paddingHorizontal: terminal ? 0 : 10, paddingTop: terminal ? 0 : 4, gap: terminal ? 0 : 2 }}>
      <If when={c().offline()}>
        <View style={{ height: terminal ? TERMINAL_ROW : 28, flexDirection: "row", alignItems: "center", gap: 8 }}>
          <If when={!terminal}>
            <Glyph name="offline" size={14} tint={colors.warn} />
          </If>
          <Text style={{ flex: 1, numberOfLines: 1, fontSize: 13, color: colors.text }}>Offline. Your message sends when you are back.</Text>
        </View>
      </If>
      <If when={run()}>
        <View accessibilityLabel="Reply status" style={{ height: terminal ? TERMINAL_ROW : 28, flexDirection: "row", alignItems: "center", gap: 8 }}>
          <If when={!terminal}>
            <Spinner size={12} tint={colors.accent} />
          </If>
          <Text style={{ flexShrink: 1, numberOfLines: 1, fontSize: 13, color: colors.text }}>{run()?.doing()}</Text>
          <Text style={{ flex: 1, fontSize: 13, color: colors.muted, fontVariant: ["tabular-nums"] }}>{step()}</Text>
          <Text style={{ fontSize: 13, color: colors.muted, fontVariant: ["tabular-nums"] }}>{run()?.seconds()} s</Text>
        </View>
      </If>
      <Each of={c().queue()} key={(q) => q.id}>
        {(q) => (
          <View style={{ minHeight: terminal ? TERMINAL_ROW : 30, flexDirection: "row", alignItems: "center", gap: 8 }}>
            <Text style={{ fontSize: 13, color: colors.muted }}>Next</Text>
            <Text style={{ flex: 1, numberOfLines: 1, fontSize: 13, color: colors.muted }}>{q().text || q().attachment?.name}</Text>
            <If when={q().text && q().attachment}>
              <Text style={{ flexShrink: 1, numberOfLines: 1, fontSize: 13, color: colors.muted }}>{q().attachment?.name}</Text>
            </If>
            <IconButton icon={{ glyph: "close" }} label="Do not send this" word="Cancel" onPress={() => store.unqueue(q().id)} />
          </View>
        )}
      </Each>
    </Rise>
  );

  const side = () => (props.below ? "bottom" : "top");

  const add = (
    <Menu
      offset={6}
      placement={side()}
      {...menuPopup({ side: side(), minWidth: 180 })}
      trigger={
        <View
          role="button"
          accessibilityLabel="Add"
          hitSlop={pointer ? undefined : 4}
          hoverStyle={{ backgroundColor: alpha(colors.text, 0.06) }}
          activeStyle={{ backgroundColor: alpha(colors.text, 0.1), ...give(0.95) }}
          focusVisibleStyle={focusRing()}
          style={{ width: terminal ? undefined : pointer ? 30 : 36, height: terminal ? TERMINAL_ROW : pointer ? 30 : 36, borderRadius: 18, alignItems: "center", justifyContent: "center", transitionProperty: "background-color, transform", transitionDuration: 150 }}
        >
          <If when={!terminal} else={<Text style={{ color: colors.muted, paddingHorizontal: TERMINAL_COLUMN }}>+</Text>}>
            <LucideIcon name="plus" size={pointer ? 17 : 20} tint={colors.muted} />
          </If>
        </View>
      }
    >
      <MenuItem onSelect={() => void photo()} accessibilityLabel="Choose a photo" {...menuItemLook()}>
        <If when={!terminal}>
          <LucideIcon name="image" {...menuItemGlyph()} />
        </If>
        <Text style={menuItemLabel()}>Choose a photo</Text>
      </MenuItem>
      <MenuItem onSelect={() => void file()} accessibilityLabel="Choose a file" {...menuItemLook()}>
        <If when={!terminal}>
          <LucideIcon name="file-text" {...menuItemGlyph()} />
        </If>
        <Text style={menuItemLabel()}>Choose a file</Text>
      </MenuItem>
    </Menu>
  );

  const answers = (
    <Menu
      offset={6}
      placement={side()}
      {...menuPopup({ side: side(), minWidth: 260 })}
      trigger={
        <View
          role="button"
          accessibilityLabel={`Answers from ${model().label}`}
          hoverStyle={{ backgroundColor: alpha(colors.text, 0.06) }}
          activeStyle={{ backgroundColor: alpha(colors.text, 0.1) }}
          focusVisibleStyle={focusRing()}
          style={{ height: terminal ? TERMINAL_ROW : 30, flexDirection: "row", alignItems: "center", gap: 5, paddingHorizontal: terminal ? TERMINAL_COLUMN : 10, borderRadius: 15, transitionProperty: "background-color", transitionDuration: 150 }}
        >
          <Text style={{ fontSize: 13, color: colors.muted }}>{model().value === "NSH" ? "NSH" : model().label}</Text>
          <If when={!terminal}>
            <Glyph name="caret-down" size={12} tint={colors.faint} />
          </If>
        </View>
      }
    >
      <Each of={models}>
        {(m) => (
          <MenuItem
            onSelect={() => store.model.set(m().value)}
            checked={store.model() === m().value}
            role="menuitemradio"
            indicatorClass={menuIndicator}
            indicator={<MenuMark kind="dot" size={menuItemSize.icon} tint={colors.text} />}
            {...menuItemLook()}
          >
            <Text style={menuItemLabel()}>{m().label}</Text>
            <Text style={{ fontSize: menuItemSize.note, color: colors.muted }}>{m().note}</Text>
          </MenuItem>
        )}
      </Each>
    </Menu>
  );

  const main = (
    <View
      onPress={() => (stops() ? store.stop() : send())}
      disabled={!stops() && !ready()}
      role="button"
      accessibilityLabel={stops() ? "Stop" : run() ? "Send after this reply" : "Send"}
      hitSlop={pointer ? undefined : 4}
      hoverStyle={{ opacity: 0.9 }}
      activeStyle={{ opacity: 0.85, ...give(0.95) }}
      focusVisibleStyle={focusRing(1)}
      style={{
        width: terminal ? undefined : pointer ? 30 : 36,
        height: terminal ? TERMINAL_ROW : pointer ? 30 : 36,
        paddingHorizontal: terminal ? TERMINAL_COLUMN : 0,
        borderRadius: 18,
        alignItems: "center",
        justifyContent: "center",
        backgroundColor: stops() || ready() ? colors.accentFill : alpha(colors.text, 0.08),
        transitionProperty: "background-color, opacity, transform",
        transitionDuration: 180,
        transitionTimingFunction: "ease-out",
      }}
    >
      <If when={!terminal} else={<Text style={{ color: stops() || ready() ? colors.onAccent : colors.faint }}>{stops() ? "Stop" : "Send"}</Text>}>
        <Swap icon={stops() ? { glyph: "stop" } : { lucide: "arrow-up" }} size={stops() ? 14 : pointer ? 16 : 19} tint={stops() || ready() ? colors.onAccent : colors.faint} />
      </If>
      <Tip label={stops() ? "Stop" : run() ? "Send after this reply" : "Send"} />
    </View>
  );

  const list = (
    <View style={{ position: "absolute", left: 0, right: 0, zIndex: 1, ...(props.below ? { top: "100%", paddingTop: 8 } : { bottom: "100%", paddingBottom: terminal ? 0 : 8 }) }}>
      <Rise from={props.below ? -6 : 6}>
        <View accessibilityLabel="Commands" style={{ ...popupSurface(), ...(terminal ? { backgroundColor: colors.background } : {}) }}>
          <Scroll ref={scroller} onScroll={(e) => (top = e.offset.y)} keyboardShouldPersistTaps="handled" style={{ height: listed() }}>
            <If when={!terminal}>
              <View style={{ position: "absolute", top: 0, left: 0, right: 0, height: COMMAND, borderRadius: 10, backgroundColor: token("accent"), translate: [0, commandY] }} />
            </If>
            <Each of={commands()} key={(s) => s.id}>
              {(s, i) => (
                <View
                  onPress={() => choose(i())}
                  onMouseEnter={() => at.set(i())}
                  role="option"
                  accessibilityLabel={s().prompt}
                  accessibilityState={{ selected: at() === i() }}
                  activeStyle={{ opacity: 0.7 }}
                  style={{ height: COMMAND, flexDirection: "row", alignItems: "center", gap: 10, paddingHorizontal: terminal ? TERMINAL_COLUMN : 10, backgroundColor: terminal && at() === i() ? token("accent") : undefined }}
                >
                  <Text style={{ width: 72, fontSize: pointer ? 13 : 15, fontWeight: "500", color: colors.text }}>/{s().command}</Text>
                  <Text style={{ flex: 1, numberOfLines: 1, fontSize: pointer ? 13 : 15, color: colors.muted }}>{s().prompt}</Text>
                  <If when={!props.slim}>
                    <Text style={{ numberOfLines: 1, fontSize: 12, color: colors.muted }}>{s().note}</Text>
                  </If>
                </View>
              )}
            </Each>
          </Scroll>
        </View>
      </Rise>
    </View>
  );

  return (
    <View>
      <If when={listing()}>{list}</If>
      <If when={!terminal}>
        <View testID="reply-phase" accessible accessibilityLabel={spoken()} accessibilityLiveRegion="polite" focusable={false} style={{ position: "absolute", width: 1, height: 1, pointerEvents: "none" }} />
      </If>
      <View
        ref={box}
        style={{
          borderRadius: terminal ? 0 : 22,
          borderCurve: "continuous",
          borderWidth: 1,
          borderColor: colors.border,
          // Glass a word can still be read on: what passes under it shows as a tint.
          ...(terminal ? {} : { ...finish.glass, backgroundColor: alpha(colors.surface, 0.84) }),
          padding: terminal ? 0 : 6,
          gap: terminal ? 0 : 2,
        }}
      >
        <If when={run() || c().offline() || c().queue().length}>{tray()}</If>
        <If when={c().attachment()}>
          {(a) => (
            <Rise style={{ padding: terminal ? 0 : 4, gap: terminal ? 0 : 6 }}>
              <AttachmentChip attachment={a()} onRemove={() => store.attach(c(), null)} />
              <If when={store.model() !== "NSH"}>
                <Text style={{ paddingHorizontal: terminal ? 0 : 4, fontSize: 12, lineHeight: 16, color: colors.muted }}>{store.model()} cannot open attachments here. It gets the name only.</Text>
              </If>
            </Rise>
          )}
        </If>
        <Input
          ref={input}
          testID="composer"
          value={c().draft()}
          onChange={({ value }) => {
            c().draft.set(value);
            if (!value) props.onCaret(null);
            dismissed.set(false);
          }}
          onCaretMove={({ pageBounds }) => untracked(c().draft) && props.onCaret({ x: pageBounds.origin.x, y: pageBounds.origin.y + pageBounds.size.height / 2 })}
          multiline
          scrollbar={height() > 110}
          // Return sends on desktops, as in chat apps there (Shift+Return
          // adds a line); phones keep return for line breaks.
          submitBehavior={pointer ? "submit" : "newline"}
          onSubmit={send}
          placeholder={props.slim ? `Message ${store.model()}` : `Message ${store.model()}, or type / for commands`}
          accessibilityLabel="Message"
          onContentSizeChange={({ size }) => height.set(Math.min(terminal ? 5 * TERMINAL_ROW : 132, Math.max(terminal ? TERMINAL_ROW : 22, size.height)))}
          style={{
            placeholderColor: colors.muted,
            caretColor: colors.accent,
            selectionColor: colors.accent,
            backgroundColor: "transparent",
            height: height() + (terminal ? 0 : 16),
            fontSize: pointer ? 15 : 16,
            lineHeight: 22,
            color: colors.text,
            paddingHorizontal: terminal ? TERMINAL_COLUMN : 10,
            paddingVertical: terminal ? 0 : 8,
          }}
        />
        <View style={{ flexDirection: "row", alignItems: "center", gap: 4 }}>
          {add}
          <If when={store.local} else={<Text style={{ paddingHorizontal: 6, fontSize: 13, color: colors.muted }}>Scripted demo</Text>}>
            {answers}
          </If>
          <View style={{ flex: 1 }} />
          <If when={run() && ready()}>
            <IconButton icon={{ glyph: "stop" }} label="Stop" onPress={() => store.stop()} />
          </If>
          {main}
        </View>
      </View>
    </View>
  );
}
