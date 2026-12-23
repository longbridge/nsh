// `nsh`: the API apps write against, on ts-lite (the part implemented so
// far; see docs/nsh-integration.md in the ts-lite repository).
import {
  batch as batchFn,
  memo,
  onCleanup,
  root,
  untracked as untrackedFn,
  userEffect,
  lookup,
  provide,
  Cell,
  track,
  write,
} from "nsh-reactive";
import { insert, rootNode } from "nsh:rt";
import { colorScheme as colorSchemeName, platformJson, setEnvironmentListener } from "native:nsh";
// The declarations' types (the module imports this one's values back).
import type { PlatformInfo } from "nsh:decl.d.ts";
import type {
  ImageProps,
  JSX,
  OS,
  OverlayProps,
  ScrollProps,
  TextProps,
  ViewProps,
} from "nsh:types";

// The types of elements, props and events (nsh's declarations).
export * from "nsh:types";

export type Accessor<T> = () => T;

export interface Signal<T> {
  (): T;
  set(value: T): void;
  update(fn: (value: T) => T): void;
}

export interface SignalOptions<T> {
  /** When a new value counts as a change (default `===`); `false`: always. */
  equals?: false | ((previous: T, next: T) => boolean);
}

function equalsOf<T>(options?: SignalOptions<T>): ((a: T, b: T) => boolean) | null {
  if (options === undefined) return null;
  const eq = options.equals;
  if (eq === undefined || eq === false) return null;
  return eq;
}

function always<T>(options?: SignalOptions<T>): boolean {
  return options !== undefined && options.equals === false;
}

export function signal<T>(value: T, options?: SignalOptions<T>): Signal<T> {
  const cell = new Cell<T>(value, equalsOf<T>(options), always<T>(options));
  const read = (): T => {
    track(cell);
    return cell.value;
  };
  read.set = (next: T): void => {
    write(cell, next);
  };
  read.update = (fn: (value: T) => T): void => {
    write(cell, fn(cell.value));
  };
  return read;
}

export function computed<T>(fn: (previous: T | undefined) => T, options?: SignalOptions<T>): Accessor<T> {
  return memo<T>(fn, equalsOf<T>(options), always<T>(options));
}

export function effect(fn: () => void | (() => void)): void {
  userEffect((): void => {
    const r: any = fn();
    if (typeof r === "function") onCleanup((): void => r());
  });
}

export function batch<T>(fn: () => T): T {
  return batchFn(fn);
}

export function untracked<T>(fn: () => T): T {
  return untrackedFn(fn);
}

export function cleanup(fn: () => void): void {
  onCleanup(fn);
}

export interface Context<T> {
  (): T;
  key: object;
}

export function context<T>(defaultValue: T): Context<T> {
  const key = {};
  const read = (): T => {
    const found = lookup(key);
    return found.found ? (found.value as T) : defaultValue;
  };
  read.key = key;
  return read;
}

export function provideContext<T>(ctx: Context<T>, value: T): void {
  provide(ctx.key, value);
}

/** Renders `app` as the app root; returns a function that removes it. */
export function mount(app: (props: any) => unknown, props?: unknown): () => void {
  return root((dispose: () => void): (() => void) => {
    const out: any = untrackedFn((): unknown => app(props === undefined ? {} : props));
    insert(rootNode, out);
    return dispose;
  });
}

// The primitives: compiled in place by the JSX compiler (`nsh-jsx`); their
// signatures type the elements' props.
export function View(props: ViewProps): JSX.Element {
  return undefined;
}
export function Text(props: TextProps): JSX.Element {
  return undefined;
}
export function Scroll(props: ScrollProps): JSX.Element {
  return undefined;
}
export function Image(props: ImageProps): JSX.Element {
  return undefined;
}
export function Overlay(props: OverlayProps): JSX.Element {
  return undefined;
}
export function List(props: any): any {
  return undefined;
}

// ----- the platform -----

/** What the platform reports, as `platformJson()` gives it. */
interface PlatformFacts {
  name: string;
  os: OS;
  version: string;
  idiom: "phone" | "pad" | "mac" | "tv" | "desktop" | "terminal";
  desktop: boolean;
  catalyst: boolean;
}

const facts: PlatformFacts = JSON.parse(platformJson());

class Platform implements PlatformInfo {
  readonly name: string = facts.name;
  readonly os: OS = facts.os;
  readonly version: string = facts.version;
  readonly idiom: "phone" | "pad" | "mac" | "tv" | "desktop" | "terminal" = facts.idiom;
  readonly desktop: boolean = facts.desktop;
  readonly catalyst: boolean = facts.catalyst;

  // `spec` read by name (its platforms are any names): dynamic.
  select<T>(spec: any): T | undefined {
    const keys: string[] = [this.name, this.os, this.desktop ? "desktop" : "mobile"];
    if (this.os !== "web") keys.push("native");
    keys.push("default");
    for (const key of keys) {
      const value: T | undefined = spec[key];
      if (value !== undefined) return value;
    }
    return undefined;
  }
}

export const platform: PlatformInfo = new Platform();

/** Bumped when the platform reports a change (`colorScheme()`, ...). */
const environment = signal<number>(0);
setEnvironmentListener((): void => {
  environment.update((n: number): number => n + 1);
});

export const colorScheme: Accessor<"light" | "dark"> = (): "light" | "dark" => {
  environment();
  return colorSchemeName() === "dark" ? "dark" : "light";
};
