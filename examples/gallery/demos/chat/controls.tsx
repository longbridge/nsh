// The chat's small controls: the gallery's looks, with the press giving a
// little under the finger and an icon that swaps for another in place.
import { createAnimatedValue, createMotion, effect, type JSX, LayoutAnimation, platform, reduceMotion, Text, untracked, View, type ViewStyle } from "nsh";
import { LucideIcon, type LucideIconName } from "../../icons";
import { alpha, colors, focusRing, iconButtonLook, motion, terminal, TERMINAL_COLUMN, TERMINAL_ROW, Tip, toneColor, type Tone } from "../../ui";
import { Glyph, type GlyphName } from "./glyphs";

/** The curve things settle with, for transitions. */
export const SETTLE = "cubic-bezier(0.22, 1, 0.36, 1)";

/** What a press does to a control's size: 97 %, small round ones 95 %. None with reduced motion. */
export const give = (scale: number): ViewStyle => (reduceMotion() || terminal ? {} : { transform: [{ scale }] });

/** Moves what the update of this turn moves in `view` alone. */
export const slide = (duration = 280): Parameters<typeof LayoutAnimation.configureNext>[0]["update"] => ({ type: "bezier", bezier: [0.22, 1, 0.36, 1], duration });

/** An icon of the chat's own glyphs or Lucide's. */
export type ChatIcon = { glyph: GlyphName } | { lucide: LucideIconName };

const iconName = (icon: ChatIcon) => ("glyph" in icon ? icon.glyph : icon.lucide);

/** Each icon is a drawing of its own: one that changes set is made anew. */
export function DrawnIcon(props: { icon: ChatIcon; size: number; tint: string }) {
  return (
    <Each of={[props.icon]} key={iconName}>
      {(item) => {
        const icon = untracked(item);
        return "glyph" in icon ? <Glyph name={icon.glyph} size={props.size} tint={props.tint} /> : <LucideIcon name={icon.lucide} size={props.size} tint={props.tint} />;
      }}
    </Each>
  );
}

/** Shows its icon; another one grows into its place as the first goes. `lively` gives it a little bounce, also when it turns `on` with the same icon. */
export function Swap(props: { icon: ChatIcon; size: number; tint: string; lively?: boolean; on?: boolean }) {
  const t = createAnimatedValue(1);
  const name = () => iconName(props.icon);
  let shown = name();
  let was = !!props.on;
  effect(() => {
    const next = name();
    const lit = !!props.lively && !!props.on && !was;
    const other = next !== shown;
    was = !!props.on;
    shown = next;
    if ((!other && !lit) || reduceMotion()) return;
    // The same icon stays in sight: it only starts smaller.
    t.set(other ? 0 : 0.5);
    t.spring(1, props.lively ? { stiffness: 420, damping: 16 } : motion.control);
  });
  return (
    <View style={{ opacity: t.interpolate({ inputRange: [0, 0.5, 1], outputRange: [0, 1, 1] }), scale: t.interpolate({ inputRange: [0, 1], outputRange: [0.5, 1], extrapolate: "extend" }) }}>
      <DrawnIcon icon={props.icon} size={props.size} tint={props.tint} />
    </View>
  );
}

/** The side of an icon button: 28 with a pointer; a finger gets 44 around 36. */
const SIDE = platform.desktop ? 28 : 36;

/** A bare icon button with its name in a tooltip; its words in the terminal. */
export function IconButton(props: {
  icon: ChatIcon;
  label: string;
  /** The terminal's word (default `label`). */
  word?: string;
  on?: boolean;
  tone?: Tone;
  lively?: boolean;
  disabled?: boolean;
  onPress: () => void;
}) {
  const tint = () => (props.on ? toneColor(props.tone ?? "accent") : colors.muted);
  if (terminal) {
    return (
      <View onPress={props.onPress} disabled={props.disabled} role="button" accessibilityLabel={props.label} accessibilityState={{ selected: props.on }} focusVisibleStyle={focusRing()} style={{ height: TERMINAL_ROW, paddingHorizontal: TERMINAL_COLUMN }}>
        <Text style={{ color: props.on ? colors.accent : colors.muted }}>{props.word ?? props.label}</Text>
      </View>
    );
  }
  const look = iconButtonLook({ disabled: () => props.disabled });
  return (
    <View
      onPress={props.onPress}
      disabled={props.disabled}
      role="button"
      accessibilityLabel={props.label}
      accessibilityState={{ selected: props.on }}
      hitSlop={platform.desktop ? undefined : (44 - SIDE) / 2}
      hoverStyle={props.disabled ? undefined : { backgroundColor: alpha(colors.text, 0.06) }}
      activeStyle={{ backgroundColor: alpha(colors.text, 0.1), ...give(0.95) }}
      disabledStyle={{ opacity: 0.4 }}
      focusVisibleStyle={focusRing()}
      style={{ ...look.style, width: SIDE, height: SIDE, borderRadius: SIDE / 2, transitionProperty: "background-color, transform", transitionDuration: 150, transitionTimingFunction: "ease-out" }}
    >
      <Swap icon={props.icon} size={platform.desktop ? 15 : 18} tint={tint()} lively={props.lively} on={props.on} />
      <Tip label={props.label} />
    </View>
  );
}

/** Comes in once: a fade and a few points up, `index` places after the first. */
export function Rise(props: { index?: number; from?: number; still?: boolean; style?: ViewStyle; children: JSX.Element }) {
  const m = createMotion(props.still ? {} : { enter: { duration: 300, delay: (props.index ?? 0) * 45, easing: undefined, keyframes: { opacity: [0, 1], translateY: [props.from ?? 6, 0] } } });
  return <View style={{ ...props.style, ...m.style }}>{props.children}</View>;
}

/** A suggestion or a follow-up: a pill of words to press. */
export function Suggestion(props: { label: string; /** It is the one chosen, where they choose. */ on?: boolean; disabled?: boolean; onPress: () => void }) {
  if (terminal) {
    return (
      <View onPress={props.onPress} disabled={props.disabled} role="button" accessibilityLabel={props.label} focusVisibleStyle={focusRing()} style={{ height: TERMINAL_ROW }}>
        <Text style={{ color: colors.accent }}>{props.on ? "•" : "›"} {props.label}</Text>
      </View>
    );
  }
  return (
    <View
      onPress={props.onPress}
      disabled={props.disabled}
      role="button"
      accessibilityLabel={props.label}
      accessibilityState={props.on === undefined ? undefined : { selected: props.on }}
      hitSlop={platform.desktop ? undefined : 3}
      hoverStyle={{ backgroundColor: alpha(colors.text, 0.05), borderColor: alpha(colors.text, 0.18) }}
      activeStyle={{ backgroundColor: alpha(colors.text, 0.09), ...give(0.97) }}
      focusVisibleStyle={focusRing()}
      style={{
        height: platform.desktop ? 32 : 38,
        paddingHorizontal: platform.desktop ? 13 : 15,
        borderRadius: 19,
        borderWidth: 1,
        borderColor: props.on ? alpha(colors.text, 0.3) : colors.border,
        backgroundColor: props.on ? alpha(colors.text, 0.08) : undefined,
        justifyContent: "center",
        transitionProperty: "background-color, border-color, transform",
        transitionDuration: 150,
        transitionTimingFunction: "ease-out",
      }}
    >
      <Text style={{ numberOfLines: 1, fontSize: platform.desktop ? 13 : 15, color: colors.text }}>{props.label}</Text>
    </View>
  );
}
