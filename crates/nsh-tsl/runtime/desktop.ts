// `nsh/desktop` on ts-lite, what is implemented: so far `Window` as off the
// desktops (its children, the app's one surface). The rest of the module is
// nsh's declarations (src/stubs.rs); see docs/nsh-integration.md in the
// ts-lite repository.

export function Window(props: { children?: any }): any {
  return props.children;
}
