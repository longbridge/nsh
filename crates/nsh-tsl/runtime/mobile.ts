// `nsh/mobile`'s hand-written exports (nsh-js's `platform_modules.rs`):
// `InputAccessoryView` (the `inputaccessory` host element on iOS, nothing
// elsewhere) and `isAvailable`. The generated `nsh/mobile` re-exports them.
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
  if (props.children !== undefined) insert(node, (): JSX.Element => props.children);
  return node;
}

/** True on iOS and Android (where the system tab bar shows; ts-lite's
 * platform facts do not say whether a platform built outside NSH has one). */
export const isAvailable: boolean = platform.os === "ios" || platform.os === "android";
