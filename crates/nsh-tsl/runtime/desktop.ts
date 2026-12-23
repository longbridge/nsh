// `nsh/desktop` on ts-lite: so far `Window` as off the desktops (its
// children, the app's one surface); see docs/nsh-integration.md in the
// ts-lite repository.

export interface WindowProps {
  id?: string;
  title?: string;
  children?: any;
}

export function Window(props: WindowProps): any {
  return props.children;
}
