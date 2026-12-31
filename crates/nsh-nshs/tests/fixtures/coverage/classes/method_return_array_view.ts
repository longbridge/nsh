interface MenuEntry { label: string; disabled: boolean; checked?: boolean | null }
class App { menu(): MenuEntry[] | null { return [{ label: "Cut", disabled: false }, { label: "Copy", disabled: true }]; } }
const labels = (app: { menu(): { label: string }[] | null }) => (app.menu() ?? []).map((e) => e.label);
console.log(labels(new App()).join());
const es: MenuEntry[] = [{ label: "A", disabled: false }];
const ls: { label: string }[] = es;
console.log(ls[0].label);
