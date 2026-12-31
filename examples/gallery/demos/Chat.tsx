import { batch, cleanup, computed, createAnimatedValue, createMotion, Easing, effect, keyboardFrame, linkedSignal, List, type ListRef, platform, type Point, reduceMotion, safeAreaInsets, signal, Text, untracked, View, type ViewRef, type ViewStyle, windowSize } from "nsh";
import { Sheet } from "nsh/base";
import { alpha, backdrop, Button, colors, finish, focusRing, follow, motion, paneWidth, RoundButton, sheetGrabber, sheetPanel, terminal, TERMINAL_COLUMN, TERMINAL_ROW } from "../ui";
import { ArtifactBody } from "./chat/artifact";
import { Composer, createCommands } from "./chat/composer";
import { give, slide, Suggestion, Swap } from "./chat/controls";
import { Mascot, MASCOT, type MascotRef } from "./chat/mark";
import { MARK, MessageRow } from "./chat/rows";
import { scenario } from "./chat/scripts";
import { Sidebar } from "./chat/sidebar";
import type { Ask } from "./chat/local";
import { type Conversation, createStore } from "./chat/store";

/** The sidebar's width, and the pane widths from which it shows and the app a reply built opens beside the conversation. */
const SIDEBAR = 232;
const WITH_SIDEBAR = 640;
const WITH_PANEL = 840;
const WITH_BOTH = 1040;

/** The strip over the conversation where no sidebar shows: its buttons, and nothing of the messages. */
const BAR = terminal ? 0 : 54;

/** What the empty state offers; `/` lists the rest. In pairs, so a narrow window breaks them two and two. */
const IDEAS = [["timer", "photo"], ["plot", "list"]].map((pair) => pair.map((id) => scenario(id).prompt));
/** The widest the composer gets, and what stands in line with it. */
const COLUMN = 680;
/** Suggestions side by side, centered; one below the other in the terminal. */
const ROW: ViewStyle = terminal ? { alignItems: "center" } : { flexDirection: "row", flexWrap: "wrap", justifyContent: "center", gap: 8 };

/**
 * An assistant that builds native interfaces in its replies. The replies are
 * scripted (`chat/scripts.ts`), the apps in them real; on a native desktop
 * the local Claude and Codex CLIs can answer instead, when chosen. This file
 * lays the parts out: the conversations, the messages with the composer
 * floating over them, and the app a reply built beside them.
 */
export function Chat(props: { /** Runs a local CLI (default: the real one). */ ask?: Ask } = {}) {
  const store = createStore(props.ask);
  const { current, empty } = store;
  const insets = safeAreaInsets();

  const beside = () => !terminal && paneWidth() >= WITH_PANEL;
  const artifact = () => current().artifact();
  const panel = () => beside() && !!artifact()?.open();
  const sidebar = computed(() => paneWidth() >= WITH_SIDEBAR && !(panel() && paneWidth() < WITH_BOTH));
  const panelWidth = () => Math.round(Math.min(480, Math.max(360, (paneWidth() - (sidebar() ? SIDEBAR : 0)) * 0.45)));
  // It gives way to the sidebar, and does not come back by itself when that goes.
  const drawer = linkedSignal<boolean>(() => {
    sidebar();
    return false;
  });
  /** The app over the conversation, where there is no room beside it. */
  const sheet = signal(false);

  // The columns make room for each other in one move: the panel comes in from
  // the edge as the conversation gives way, and leaves faster than it came.
  const away = createAnimatedValue(untracked(panel) ? 0 : 1);
  const panelMounted = signal(untracked(panel));
  /** The app the panel shows, kept while it leaves. */
  let leaving = untracked(artifact);
  let open = untracked(panel);
  effect(() => {
    const now = panel();
    if (now) leaving = artifact();
    if (now === open) return;
    open = now;
    if (now) untracked(() => panelMounted.set(true));
    if (reduceMotion()) {
      away.set(now ? 0 : 1);
      if (!now) untracked(() => panelMounted.set(false));
      return;
    }
    void away.timing(now ? 0 : 1, { duration: now ? 340 : 220, easing: Easing.bezier(0.22, 1, 0.36, 1) }).then(() => panelMounted.set(untracked(panel)));
  });
  let root: ViewRef | undefined;
  let columns = untracked(() => `${panel()}${sidebar()}`);
  effect(() => {
    const next = `${panel()}${sidebar()}`;
    if (next !== columns && !reduceMotion() && !terminal) root?.animateLayout(slide(panel() ? 340 : 220));
    columns = next;
  });

  // --- The empty state and the composer's place -----------------------------

  const pane = signal({ width: 0, height: 0 });
  const composer = signal(terminal ? 4 * TERMINAL_ROW : 92);
  const lead = signal(0);
  const commands = createCommands(store);
  /** The command list is open: it covers the suggestions, so they step aside. */
  const choosing = commands.listing;
  const ideas = signal(0);
  /** Room for the composer in the middle, with its suggestions under it. */
  const roomy = () => !terminal && pane().width >= 560 && pane().height >= 460;
  /** The top of the lead, the composer and the suggestions as one block, a little above the middle. */
  const top = () => Math.max(24, (pane().height - lead() - composer() - ideas()) * 0.44);
  /** How far up the composer stands from the bottom. */
  const raised = () => (empty() && roomy() ? Math.max(0, pane().height - top() - lead() - composer()) : 0);
  const leadTop = () => (roomy() ? top() : Math.max(terminal ? TERMINAL_ROW : 48, (pane().height - composer() - ideas() - lead()) * 0.45));
  let place: ViewRef | undefined;
  const words = createAnimatedValue(1);

  // The mascot stands over the words. A first message takes it to the reply,
  // where it becomes the small mark; anything else that leaves the empty
  // state fades it.
  let mascot: MascotRef | undefined;
  const present = signal(true);
  const shown = createAnimatedValue(1);
  /** Hears where the small mark of the reply is while the mascot is on its way to it. */
  let landing: ((at: Point) => void) | undefined;
  /** The next step of its leaving: giving up on a small mark that does not show, or going once it has faded. */
  let leave: number | undefined;
  cleanup(() => clearTimeout(leave));
  const meet = () => {
    // It may still be on its way to a reply that was left.
    clearTimeout(leave);
    landing = undefined;
    if (untracked(store.flying)) {
      mascot?.home();
      shown.set(0);
    }
    batch(() => {
      store.flying.set(false);
      present.set(true);
    });
    if (reduceMotion()) shown.set(1);
    else shown.timing(1, { duration: 260, delay: 140, easing: Easing.out(Easing.cubic) });
  };
  const part = () => {
    const c = current();
    const messages = c.messages();
    const fade = () => {
      landing = undefined;
      store.flying.set(false);
      if (reduceMotion()) shown.set(0);
      else shown.timing(0, { duration: 110, easing: Easing.in(Easing.quad) });
      clearTimeout(leave);
      leave = setTimeout(() => present.set(false), reduceMotion() ? 0 : 130);
    };
    if (terminal || reduceMotion() || messages.length > 2 || !store.arriving.has(messages[0].id) || c.offline()) return fade();
    store.flying.set(true);
    leave = setTimeout(fade, 200);
    landing = (at) => {
      clearTimeout(leave);
      landing = undefined;
      void mascot?.become(at, MARK).then((landed) => {
        if (!landed) return;
        batch(() => {
          store.flying.set(false);
          present.set(false);
        });
      });
    };
  };
  /** The lead stays until it has faded. */
  const greeting = signal(true);
  let wasEmpty = true;
  effect(() => {
    const now = empty();
    if (now === wasEmpty) return;
    wasEmpty = now;
    untracked(() => {
      if (now) greeting.set(true);
      if (now) meet();
      else part();
    });
    if (reduceMotion()) {
      words.set(now ? 1 : 0);
      untracked(() => greeting.set(now));
      return;
    }
    if (!terminal) place?.animateLayout(slide(420));
    // The words leave ahead of the composer, and come back behind it.
    if (now) words.timing(1, { duration: 260, delay: 140, easing: Easing.out(Easing.cubic) });
    else void words.timing(0, { duration: 110, easing: Easing.in(Easing.quad) }).then(() => greeting.set(untracked(empty)));
  });

  /** From the layout's own terms, not its result: a breakpoint crossed belongs to the same move. */
  const slim = () => paneWidth() - (sidebar() ? SIDEBAR : 0) - (panel() ? panelWidth() : 0) < 480;
  const gutter = () => (terminal ? TERMINAL_COLUMN : slim() ? 12 : 20);
  const bottom = () => (terminal ? 0 : keyboardFrame().height > 0 ? 8 : Math.max(slim() ? 10 : 16, insets().bottom));

  const greet = (
    <>
      <View
        onLayout={(e) => lead.set(e.bounds.size.height)}
        style={{ position: "absolute", left: 0, right: 0, top: leadTop(), alignItems: "center", paddingHorizontal: 24, paddingBottom: terminal ? TERMINAL_ROW : 26, gap: terminal ? TERMINAL_ROW : 14, opacity: words, pointerEvents: empty() ? "auto" : "none" }}
      >
        <If when={!terminal}>
          {/* The mascot's place; its picture has room under its feet. */}
          <View style={{ height: MASCOT.height - 10 }} />
        </If>
        <Text style={{ fontSize: slim() ? 24 : 28, lineHeight: slim() ? 30 : 34, fontWeight: "600", letterSpacing: -0.4, color: colors.text, textAlign: "center" }}>What should we build?</Text>
        <Text style={{ maxWidth: 400, fontSize: 14, lineHeight: 20, color: colors.muted, textAlign: "center" }}>The replies here are scripted. The apps they build are real, and run in the conversation.</Text>
      </View>
      <If when={!(slim() && keyboardFrame().height > 0)}>
        <View
          onLayout={(e) => ideas.set(e.bounds.size.height)}
          style={{ position: "absolute", left: 0, right: 0, bottom: roomy() ? undefined : composer(), top: roomy() ? top() + lead() + composer() : undefined, alignItems: "center", paddingHorizontal: gutter(), paddingBottom: terminal ? TERMINAL_ROW : 14, opacity: words, pointerEvents: empty() && !choosing() ? "auto" : "none" }}
        >
          <View
            accessibilityElementsHidden={choosing()}
            importantForAccessibility={choosing() ? "no-hide-descendants" : "auto"}
            style={{ ...ROW, maxWidth: COLUMN, opacity: choosing() ? 0 : 1, transitionProperty: "opacity", transitionDuration: reduceMotion() ? 0 : 120 }}
          >
            <Each of={IDEAS}>
              {(pair) => (
                <View style={{ ...ROW, maxWidth: "100%" }}>
                  <Each of={pair()}>{(text) => <Suggestion label={text()} disabled={choosing()} onPress={() => store.say(untracked(current), { text: text() })} />}</Each>
                </View>
              )}
            </Each>
          </View>
        </View>
      </If>
    </>
  );

  // --- The conversation -----------------------------------------------------

  let list: ListRef | undefined;
  const following = signal(true);
  const toEnd = () => {
    following.set(true);
    untracked(current).place.row = null;
    list?.scrollToEnd({ animated: !reduceMotion() });
  };
  // What the user sends brings them back to the end, wherever they were.
  let sent = "";
  effect(() => {
    const last = current().messages().findLast((m) => m.kind === "user");
    if (last && last.id !== sent && store.arriving.has(last.id)) setTimeout(toEnd, 0);
    sent = last?.id ?? "";
  });

  const openApp = () => {
    const a = untracked(artifact);
    if (!a) return;
    if (untracked(beside)) a.open.set(true);
    else sheet.set(true);
  };

  const messages = (c: Conversation) => {
    let dragging = false;
    let own: ListRef | undefined;
    const start = c.place.row;
    following.set(start === null);
    const settled = () => (dragging = false);
    const come = createMotion(untracked(c.messages).length > 2 ? { enter: { duration: 180, easing: Easing.out(Easing.quad), keyframes: { opacity: [0, 1] } } } : {});
    return (
      // One selection across messages, over the rows that are mounted.
      <View selectable style={{ flex: 1, marginTop: sidebar() ? 0 : BAR, ...come.style }}>
        <List
          ref={(r: ListRef) => {
            list = own = r;
            // By row, not by points: the rows above are only estimates until they show.
            if (start) setTimeout(() => r.scrollToIndex({ index: start.index, viewOffset: -start.offset, animated: false }), 0);
          }}
          testID="messages"
          each={c.messages()}
          keyExtractor={(m) => m.id}
          estimatedItemSize={120}
          initialScrollAtEnd={start === null}
          maintainVisibleContentPosition={{ autoscrollToBottomThreshold: 40, animated: true }}
          keyboardDismissMode="interactive"
          // A button in a reply works on the first press, with the keyboard up too.
          keyboardShouldPersistTaps="handled"
          fadingEdgeLength={terminal ? 0 : { start: 12, end: 0 }}
          scrollbarInset={{ bottom: composer() }}
          scrollEventThrottle={100}
          // A card that grows with a layout animation leaves the end behind;
          // whoever was reading there still is.
          onContentSizeChange={() => untracked(following) && !dragging && setTimeout(() => untracked(following) && list?.scrollToEnd({ animated: !reduceMotion() }), 0)}
          onScrollDragStart={() => (dragging = true)}
          onScroll={(e) => {
            const end = e.offset.y + e.size.height >= e.contentSize.height - 40;
            if (dragging || end) following.set(end);
            if (end) c.place.row = null;
            else void own?.measureScrollPosition().then((row) => untracked(current) === c && !untracked(following) && (c.place.row = row));
          }}
          onMomentumEnd={settled}
          onScrollEnd={settled}
          style={{ flex: 1 }}
          contentStyle={{ paddingTop: terminal ? 0 : sidebar() ? 28 : 12, paddingBottom: composer() + (terminal ? 0 : 8) }}
        >
          {(item) => <MessageRow store={store} c={c} item={item} beside={beside()} onOpen={openApp} onMark={(at) => landing?.(at)} />}
        </List>
      </View>
    );
  };

  const jump = follow(() => (following() || empty() ? 0 : 1), motion.settle);

  /** Where no sidebar shows: the conversations and a new one. */
  const bar = (
    <View style={{ position: "absolute", top: terminal ? 0 : 10, left: gutter(), right: gutter(), flexDirection: "row", justifyContent: "space-between", pointerEvents: "box-none" }}>
      <If when={!terminal} else={<Button label="Conversations" variant="secondary" onPress={() => drawer.set(true)} />}>
        <GlassButton icon="panel-left" label="Conversations" onPress={() => drawer.set(true)} />
        <GlassButton icon="pencil" label="New chat" onPress={store.create} />
      </If>
    </View>
  );

  const conversation = (
    <View style={{ flex: 1, marginEnd: panel() ? panelWidth() : 0, paddingBottom: "env(keyboard-inset-height)" }}>
      <View onLayout={(e) => pane.set({ width: e.bounds.size.width, height: e.bounds.size.height })} onMouseMove={(e) => empty() && mascot?.pointer(e.pagePosition)} onMouseLeave={() => mascot?.pointer(null)} style={{ flex: 1, overflow: "hidden" }}>
        {(() => {
          const c = current();
          return <If when={c.messages().length > 0}>{messages(c)}</If>;
        })()}
        <If when={greeting() && pane().height > 0}>{greet}</If>
        <If when={!terminal && present() && lead() > 0}>
          <View style={{ position: "absolute", left: (pane().width - MASCOT.width) / 2, top: leadTop(), opacity: shown, pointerEvents: empty() ? "auto" : "none" }}>
            <Mascot ref={(m) => (mascot = m)} />
          </View>
        </If>

        <If when={!terminal && !empty()}>
          {/* What scrolls under the composer ends there, instead of showing through below it. */}
          <View style={{ position: "absolute", left: 0, right: 0, bottom: 0, height: bottom() + 30, pointerEvents: "none", backgroundImage: `linear-gradient(to bottom, ${alpha(colors.background, 0)}, ${colors.background} 60%)` }} />
        </If>

        <View
          style={{
            position: "absolute",
            right: gutter(),
            left: gutter(),
            bottom: composer() + 6,
            alignItems: "center",
            pointerEvents: following() || empty() ? "none" : "box-none",
            visibility: terminal && following() ? "hidden" : undefined,
            opacity: jump,
            scale: jump.interpolate({ inputRange: [0, 1], outputRange: [0.8, 1] }),
          }}
        >
          <RoundButton icon="arrow-down" label="Jump to the latest message" title="Latest" variant="secondary" onPress={toEnd} />
        </View>

        <View
          ref={place}
          onLayout={(e) => composer.set(e.bounds.size.height)}
          style={{ position: "absolute", left: 0, right: 0, bottom: raised(), paddingHorizontal: gutter(), paddingBottom: bottom(), opacity: pane().height > 0 ? 1 : 0, pointerEvents: "box-none" }}
        >
          <View style={{ width: "100%", maxWidth: COLUMN, alignSelf: "center" }}>
            <Composer store={store} commands={commands} slim={slim()} below={empty() && roomy()} room={empty() && roomy() ? raised() : pane().height - composer() - (sidebar() ? 0 : BAR)} onCaret={(at) => empty() && mascot?.caret(at)} />
          </View>
        </View>
        <If when={!sidebar()}>{bar}</If>
      </View>
    </View>
  );

  return (
    <View ref={root} style={{ flex: 1, flexDirection: "row", backgroundColor: colors.background, overflow: "hidden" }}>
      <If when={sidebar()}>
        <View style={{ width: SIDEBAR, borderEndWidth: 1, borderEndColor: colors.line, padding: terminal ? 0 : 10, paddingBottom: 0 }}>
          <Sidebar store={store} />
        </View>
      </If>
      {conversation}
      <If when={panelMounted() ? (panel() ? artifact() : leaving) : null}>
        {(a) => (
          <View style={{ position: "absolute", top: 0, bottom: 0, end: 0, width: panelWidth(), backgroundColor: colors.background, borderStartWidth: 1, borderStartColor: colors.line, translate: [away.mul(untracked(panelWidth)), 0] }}>
            <ArtifactBody store={store} artifact={a()} onClose={() => a().open.set(false)} />
          </View>
        )}
      </If>

      <Sheet open={drawer() && !sidebar()} onOpenChange={({ open }) => drawer.set(open)} side="left" backdropStyle={backdrop()} popupStyle={{ ...sheetPanel("left"), width: Math.min(290, windowSize().width - 64), paddingHorizontal: 10 }} accessibilityLabel="Conversations">
        {/* A desktop window keeps its own buttons in this corner. */}
        <View style={{ flex: 1, paddingTop: platform.os === "macos" ? 32 : 0 }}>
          <Sidebar store={store} onChoose={() => drawer.set(false)} />
        </View>
      </Sheet>
      <Sheet open={sheet() && !beside() && !!artifact()} onOpenChange={({ open }) => sheet.set(open)} closeOnSwipe backdropStyle={backdrop()} popupStyle={sheetPanel("bottom")} accessibilityLabel="Focus timer">
        <View style={sheetGrabber()} />
        <If when={artifact()}>{(a) => <ArtifactBody store={store} artifact={a()} sheet onClose={() => sheet.set(false)} />}</If>
      </Sheet>
    </View>
  );
}

/** A round button of the strip over the conversation. */
function GlassButton(props: { icon: "panel-left" | "pencil"; label: string; onPress: () => void }) {
  return (
    <View
      onPress={props.onPress}
      role="button"
      accessibilityLabel={props.label}
      hitSlop={platform.desktop ? undefined : 2}
      activeStyle={{ opacity: 0.7, ...give(0.95) }}
      focusVisibleStyle={focusRing()}
      style={{ width: platform.desktop ? 34 : 40, height: platform.desktop ? 34 : 40, borderRadius: 20, borderWidth: 1, alignItems: "center", justifyContent: "center", ...finish.glass, transitionProperty: "opacity, transform", transitionDuration: 150 }}
    >
      <Swap icon={{ lucide: props.icon }} size={platform.desktop ? 16 : 18} tint={colors.text} />
    </View>
  );
}
