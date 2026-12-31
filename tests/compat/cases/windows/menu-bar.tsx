// A case of the API's test suite (docs/dev/compatibility.md): `MenuBar` of
// `nsh/base`, run as on Windows (`platform windows`), where it draws the
// application menu the app set as a bar of menus, each part in the app's
// look: the menus' titles, their popups, the rows, a row's shortcut, a
// checked row's check mark and the lines between groups. A row with a role
// runs its handler too. Its script checks each.
import { Menu } from "nsh/desktop";
import { signal, Text, View } from "nsh";
import { MenuBar } from "nsh/base";

function App() {
  const infos = signal(0);
  Menu.setApplicationMenu([
    {
      label: "Tools",
      submenu: [
        { label: "Run", shortcut: "mod+r", onSelect: () => {} },
        { type: "separator" },
        { label: "Watch", checked: true, onSelect: () => {} },
        { role: "about", label: "Info", onSelect: () => infos.set(infos() + 1) },
      ],
    },
  ]);
  return (
    <View style={{ flex: 1, paddingTop: 20 }}>
      <MenuBar
        titleClass="h-[28px] bg-[#110000]"
        popupClass="bg-[#220000]"
        itemClass="h-[26px] bg-[#330000]"
        shortcutClass="text-[#440000]"
        checkClass="text-[#550000]"
        separatorClass="h-[3px] bg-[#660000]"
      />
      <Text>Infos: {infos()}</Text>
    </View>
  );
}

export default App;
