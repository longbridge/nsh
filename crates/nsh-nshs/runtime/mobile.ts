// `nsh/mobile`'s hand-written exports (nsh-js's `platform_modules.rs`):
// `InputAccessoryView` (the `inputaccessory` host element on iOS, nothing
// elsewhere), `isAvailable` and `setSupportedOrientations`. The generated `nsh/mobile` re-exports them.
import { setOrientations, tabBarShown } from "native:nsh";
import { element, insert, spread } from "nsh:rt";
import { platform } from "nsh:impl";
import type { JSX, StyleProp, ViewStyle } from "nsh:types";

export interface InputAccessoryViewProps {
  /** Inputs with this `inputAccessoryViewID` show the view over the keyboard. */
  nativeID: string;
  style?: StyleProp<ViewStyle>;
  class?: string;
  children?: JSX.Element;
}

/** A bar over the keyboard of the inputs whose `inputAccessoryViewID` is its
 * `nativeID` (iOS's `inputAccessoryView`): as wide as the window and as tall
 * as its content, moving with the keyboard natively. It renders nothing where
 * it is placed in the tree, and nothing at all off iOS. */
export function InputAccessoryView(props: InputAccessoryViewProps): JSX.Element {
  if (platform.os !== "ios") return null;
  const node = element("inputaccessory");
  spread(node, props);
  insert(node, (): JSX.Element => props.children);
  return node;
}

/** A tab's icon, a value `TabBar.setItems` and `TabBarController.items`
 * take: a platform symbol by name, an SVG document, or both (the symbol
 * where the platform has symbols). It is not an element of the tree. */
export function Icon(props: { symbol: string; svg?: string } | { svg: string; symbol?: string }): JSX.Element {
  const icon: any = {};
  if (props.svg !== undefined) icon.svg = props.svg;
  if (props.symbol !== undefined) icon.symbol = props.symbol;
  return icon;
}

/** True on iOS (and Mac Catalyst) and Android, unless a platform built
 * outside NSH shows no system tab bar there. */
export const isAvailable: boolean = tabBarShown();

/** Sets the orientations the screen may take while no page shown sets its own
 * `supportedOrientations`; `[]` gives back the ones the app declares. iOS and
 * Android; the other platforms ignore it. */
export function setSupportedOrientations(
  orientations: ("portrait" | "portrait-upside-down" | "landscape" | "landscape-left" | "landscape-right")[],
): void {
  const names: any = orientations;
  const named = Array.isArray(names) && names.every((n: any): boolean => typeof n === "string") && setOrientations(names);
  if (!named) throw new TypeError("setSupportedOrientations: expected a list of orientation names");
}
