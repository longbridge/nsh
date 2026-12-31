// `m ?? { ... }` with an object literal not of the left side's type: their
// union, as TypeScript gives the literal no contextual type.
interface Mods { control: boolean; alt: boolean; altGraph: boolean }
let last: Mods | undefined = undefined as Mods | undefined;
const f = (on: boolean) => (on ? (last ?? { control: false, alt: true }) : { control: true, alt: false });
const m = f(true);
console.log(m.control, m.alt, f(false).control);
last = { control: true, alt: true, altGraph: true };
console.log(f(true).control);
