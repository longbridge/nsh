// An interface's overloads returning `void` and a value: a class whose
// method has the same overloads implements it, and an overloaded function
// is such a member (as in TypeScript).
type KeyHandler = (e: { keystroke: string }) => void;
interface Keymap {
  bind(keystroke: string, handler: KeyHandler): () => void;
  bind(keystroke: string, action: string | null): void;
  label(keystroke: string): string;
}
class KeymapImpl implements Keymap {
  bind(keystroke: string, handler: KeyHandler): () => void;
  bind(keystroke: string, action: string | null): void;
  bind(first: any, second?: any): any {
    if (typeof second === "string" || second === null) return undefined;
    return (): void => console.log("removed", first);
  }
  label(keystroke: string): string {
    return keystroke.toUpperCase();
  }
}
const keymap: Keymap = new KeymapImpl();
console.log(keymap.label("mod+k"));
const off = keymap.bind("mod+k", (e: { keystroke: string }): void => {});
off();
keymap.bind("mod+r", "app::Rename");

function bind(keystroke: string, handler: KeyHandler): () => void;
function bind(keystroke: string, action: string | null): void;
function bind(first: any, second?: any): any {
  if (typeof second === "string" || second === null) return undefined;
  return (): void => console.log("unbound", first);
}
const plain: { bind(k: string, h: KeyHandler): () => void; bind(k: string, a: string | null): void } = { bind: bind };
plain.bind("a", (e: { keystroke: string }): void => {})();
plain.bind("b", null);
