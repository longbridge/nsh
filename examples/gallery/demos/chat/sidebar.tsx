// The conversations: a new one, a search, and the rest by day. Rows have set
// heights, so one selection can slide from row to row behind them.
import { cleanup, computed, LayoutAnimation, platform, reduceMotion, Scroll, signal, Text, token, untracked, View } from "nsh";
import { ContextMenu, Input, Menu, MenuItem, MenuSeparator } from "nsh/base";
import { LucideIcon, type LucideIconName } from "../../icons";
import { Button, colors, focusRing, follow, menuItemGlyph, menuItemLabel, menuItemLook, menuPopup, menuSeparator, motion, radius, Spinner, terminal, TERMINAL_COLUMN, TERMINAL_ROW, wholeRows } from "../../ui";
import { Rise } from "./controls";
import { Glyph } from "./glyphs";
import type { Conversation, Store } from "./store";

const ROW = terminal ? TERMINAL_ROW : platform.desktop ? 32 : 46;
const HEAD = terminal ? 2 * TERMINAL_ROW : platform.desktop ? 34 : 40;

type Item = { head: string } | { c: Conversation };

/** The day a time falls in, in the sidebar's words. */
function day(at: number): string {
  const midnight = new Date();
  midnight.setHours(0, 0, 0, 0);
  if (at >= midnight.getTime()) return "Today";
  return at >= midnight.getTime() - 86_400_000 ? "Yesterday" : "Earlier";
}

/** Whether `c` has `query` in its title or its messages. */
const matches = (c: Conversation, query: string) =>
  !query || c.title().toLowerCase().includes(query) || c.messages().some((m) => (m.kind === "user" ? m.text : m.md).toLowerCase().includes(query));

export function Sidebar(props: { store: Store; onChoose?: () => void }) {
  const { store } = props;
  const query = signal("");
  const renaming = signal<Conversation | null>(null);
  const items = computed((): Item[] => {
    const q = query().trim().toLowerCase();
    const found = store.all().filter((c) => matches(c, q)).sort((a, b) => b.at() - a.at());
    const out: Item[] = [];
    for (const head of ["Pinned", "Today", "Yesterday", "Earlier"]) {
      const group = found.filter((c) => (c.pinned() ? "Pinned" : day(c.at())) === head);
      if (group.length) out.push({ head }, ...group.map((c) => ({ c })));
    }
    return out;
  });
  /** Where the open conversation's row is, `null` when it is not listed. */
  const place = computed(() => {
    let y = 0;
    for (const item of items()) {
      if ("c" in item && item.c === store.current()) return y;
      y += "c" in item ? ROW : HEAD;
    }
    return null;
  });
  let last = untracked(place) ?? 0;
  const y = follow(() => (last = place() ?? last), motion.move);
  const seen = follow(() => (place() === null ? 0 : 1));

  /** Rows open and close their place as conversations come, go and move. */
  const rearrange = (change: () => void) => {
    if (!reduceMotion() && !terminal) LayoutAnimation.configureNext({ duration: 260, create: { type: "easeOut", property: "opacity" }, update: { type: "bezier", bezier: [0.22, 1, 0.36, 1] }, delete: { type: "easeIn", property: "opacity", duration: 120 } });
    change();
  };
  // Taken back here, where it was done: a toast would lie over the composer.
  const deleted = signal<{ title: string; undo: () => void; forget: () => void } | null>(null);
  let expires: number | undefined;
  /** The time to take it back is over. */
  const forget = () => {
    clearTimeout(expires);
    untracked(deleted)?.forget();
  };
  const remove = (c: Conversation) => {
    forget();
    expires = setTimeout(() => {
      forget();
      deleted.set(null);
    }, 8000);
    rearrange(() => deleted.set({ title: untracked(c.title), ...store.remove(c) }));
  };
  const undo = () => {
    const last = untracked(deleted);
    clearTimeout(expires);
    rearrange(() => {
      deleted.set(null);
      last?.undo();
    });
  };
  cleanup(forget);

  const entry = (icon: LucideIconName, label: string, onSelect: () => void, danger = false) => (
    <MenuItem onSelect={onSelect} destructive={danger} {...menuItemLook()}>
      <If when={!terminal}>
        <LucideIcon name={icon} {...menuItemGlyph({ danger })} />
      </If>
      <Text style={menuItemLabel({ danger })}>{label}</Text>
    </MenuItem>
  );
  const choices = (c: Conversation) => (
    <>
      {entry("star", c.pinned() ? "Unpin" : "Pin", () => rearrange(() => c.pinned.set(!c.pinned())))}
      {entry("pencil", "Rename", () => renaming.set(c))}
      <MenuSeparator style={menuSeparator()} />
      {entry("trash", "Delete", () => remove(c), true)}
    </>
  );

  const row = (c: Conversation) => {
    const selected = () => store.current() === c;
    const menu = signal(false);
    const rename = (title: string) => {
      if (renaming() !== c) return;
      if (title.trim()) c.title.set(title.trim());
      renaming.set(null);
    };
    let typed = untracked(c.title);
    return (
      <ContextMenu
        {...menuPopup()}
        trigger={
          <View
            onPress={() => {
              store.open(c);
              props.onChoose?.();
            }}
            role="button"
            accessibilityLabel={c.title()}
            accessibilityState={{ selected: selected() }}
            hoverStyle={selected() ? undefined : { backgroundColor: token("hover") }}
            activeStyle={{ opacity: 0.7 }}
            focusVisibleStyle={focusRing(-2)}
            class="group"
            style={{ height: ROW, flexDirection: "row", alignItems: "center", gap: 6, paddingStart: terminal ? TERMINAL_COLUMN : 10, paddingEnd: terminal ? TERMINAL_COLUMN : 4, borderRadius: radius.control, borderCurve: "continuous", backgroundColor: terminal && selected() ? token("accent") : undefined, transitionProperty: "opacity, background-color", transitionDuration: 150 }}
          >
            <If
              when={renaming() === c}
              else={<Text style={{ flex: 1, numberOfLines: 1, fontSize: platform.desktop ? 13 : 16, fontWeight: c.unread() ? "600" : "400", color: selected() || c.unread() ? colors.text : colors.muted }}>{c.title()}</Text>}
            >
              <Input
                autoFocus
                selectTextOnFocus
                defaultValue={c.title()}
                accessibilityLabel="Conversation title"
                onChange={({ value }) => (typed = value)}
                onSubmit={({ text }) => rename(text)}
                onBlur={() => rename(typed)}
                style={{ flex: 1, height: terminal ? TERMINAL_ROW : ROW - 6, fontSize: platform.desktop ? 13 : 16, color: colors.text, caretColor: colors.accent, selectionColor: colors.accent, backgroundColor: "transparent" }}
              />
            </If>
            <If when={c.run()}>
              <If when={!terminal} else={<Text style={{ color: colors.accent }}>…</Text>}>
                <View accessibilityLabel="Writing a reply" style={{ width: 20, alignItems: "center" }}>
                  <Spinner size={11} tint={colors.accent} />
                </View>
              </If>
            </If>
            <If when={c.unread() && !c.run()}>
              <View accessibilityLabel="Unread" style={{ width: 20, height: terminal ? TERMINAL_ROW : undefined, alignItems: "center" }}>
                <If when={!terminal} else={<Text style={{ color: colors.accent }}>●</Text>}>
                  <View style={{ width: 7, height: 7, borderRadius: 4, backgroundColor: colors.accent }} />
                </If>
              </View>
            </If>
            <If when={platform.desktop && !terminal && renaming() !== c}>
              <Menu
                open={menu()}
                onOpenChange={({ open }) => menu.set(open)}
                offset={4}
                {...menuPopup()}
                class={menu() ? "" : "opacity-0 transition-opacity duration-150 group-hover:opacity-100 group-focus-within:opacity-100"}
                trigger={
                  <View role="button" accessibilityLabel={`More for ${c.title()}`} hoverStyle={{ backgroundColor: token("hover") }} focusVisibleStyle={focusRing()} style={{ width: 24, height: 24, borderRadius: 6, alignItems: "center", justifyContent: "center", backgroundColor: menu() ? token("hover") : undefined }}>
                    <LucideIcon name="ellipsis" size={15} tint={colors.muted} />
                  </View>
                }
              >
                {choices(c)}
              </Menu>
            </If>
          </View>
        }
      >
        {choices(c)}
      </ContextMenu>
    );
  };

  return (
    <View style={{ flex: 1, gap: terminal ? 0 : 8 }}>
      <Button
        label="New chat"
        icon="plus"
        variant="secondary"
        onPress={() => {
          store.create();
          props.onChoose?.();
        }}
      />
      <View style={{ height: terminal ? TERMINAL_ROW : platform.desktop ? 32 : 44, flexDirection: "row", alignItems: "center", gap: 6, paddingHorizontal: terminal ? TERMINAL_COLUMN : 10 }}>
        <If when={!terminal}>
          <LucideIcon name="search" size={14} tint={colors.faint} />
        </If>
        <Input
          value={query()}
          onChange={({ value }) => query.set(value)}
          placeholder="Search"
          accessibilityLabel="Search conversations"
          autoCapitalize="none"
          autoCorrect={false}
          style={{ flex: 1, height: terminal ? TERMINAL_ROW : 30, fontSize: platform.desktop ? 13 : 16, color: colors.text, placeholderColor: colors.muted, caretColor: colors.accent, selectionColor: colors.accent, backgroundColor: "transparent" }}
        />
        <If when={query()}>
          <View onPress={() => query.set("")} role="button" accessibilityLabel="Clear the search" hitSlop={8} hoverStyle={{ backgroundColor: token("hover") }} focusVisibleStyle={focusRing()} style={{ minWidth: 20, height: terminal ? TERMINAL_ROW : 20, borderRadius: 10, alignItems: "center", justifyContent: "center" }}>
            <If when={!terminal} else={<Text style={{ color: colors.muted }}>×</Text>}>
              <Glyph name="close" size={12} tint={colors.muted} />
            </If>
          </View>
        </If>
      </View>
      <Scroll style={{ flex: 1 }} fadingEdgeLength={terminal ? 0 : 12} keyboardShouldPersistTaps="handled">
        <View style={{ paddingBottom: wholeRows(16) }}>
          <If when={!terminal}>
            <View style={{ position: "absolute", top: 0, left: 0, right: 0, height: ROW, borderRadius: radius.control, borderCurve: "continuous", backgroundColor: token("accent"), opacity: seen, translate: [0, y] }} />
          </If>
          <Each of={items()} key={(i) => ("c" in i ? i.c.id : i.head)}>
            {(item) => {
              const it = untracked(item);
              if ("c" in it) return row(it.c);
              return (
                <View style={{ height: HEAD, justifyContent: "flex-end", paddingBottom: terminal ? 0 : 6, paddingHorizontal: terminal ? TERMINAL_COLUMN : 10 }}>
                  <Text style={{ fontSize: 12, fontWeight: "500", color: colors.muted }}>{it.head}</Text>
                </View>
              );
            }}
          </Each>
          <If when={!items().length}>
            <Text style={{ paddingHorizontal: 10, paddingTop: wholeRows(16), fontSize: 13, color: colors.muted }}>Nothing found for “{query().trim()}”.</Text>
          </If>
        </View>
      </Scroll>
      <If when={deleted()}>
        {(d) => (
          <Rise style={{ flexDirection: "row", alignItems: "center", gap: 6, minHeight: ROW, paddingStart: terminal ? TERMINAL_COLUMN : 10, marginBottom: terminal ? 0 : 10 }}>
            <Text style={{ flex: 1, numberOfLines: 1, fontSize: 13, color: colors.muted }}>Deleted “{d().title}”</Text>
            <Button label="Undo" size="small" variant="secondary" onPress={undo} />
          </Rise>
        )}
      </If>
    </View>
  );
}
