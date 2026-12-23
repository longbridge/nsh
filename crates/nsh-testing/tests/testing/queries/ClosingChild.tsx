// A component that makes its children only while it shows them (`Sheet`,
// `Popover`), its one child an expression that reads what closing it clears.
import { cleanup, ErrorBoundary, mount, signal, Text, View } from "nsh";
import { Popover, Sheet } from "nsh/base";

type User = { name: string };
const fade = {
  closeOnPressOutside: false,
  popupClass: "transition-opacity duration-150",
  popupEndingClass: "opacity-0",
};
const Button = (props: { id: string; onPress: () => void }) => (
  <View testID={props.id} style={{ width: 40, height: 40 }} onPress={props.onPress} />
);

function SheetCase() {
  const user = signal<User | null>({ name: "Ann" });
  const card = (u: User) => (
    <View>
      <Text>{`Sheet ${u.name}`}</Text>
      <Button id="sheet-clear" onPress={() => user.set(null)} />
    </View>
  );
  return <Sheet open={user() !== null}>{card(user()!)}</Sheet>;
}

// Open as long as there is a user; its card is made for that user.
function PopoverCase() {
  const user = signal<User | null>({ name: "Bob" });
  const released = signal("");
  const card = (u: User) => {
    cleanup(() => released.set(released() + u.name));
    return <Text>{`Popover ${u.name}`}</Text>;
  };
  return (
    <>
      <Button id="popover-clear" onPress={() => user.set(null)} />
      <Button id="popover-set" onPress={() => user.set({ name: "Cid" })} />
      <Text>{`Released ${released()}.`}</Text>
      <Popover {...fade} open={user() !== null} trigger={<View style={{ width: 40, height: 40 }} />}>
        {card(user()!)}
      </Popover>
    </>
  );
}

// Closed by its own trigger: the app clears the user as it hears of it.
function OwnCase() {
  const user = signal<User | null>(null);
  return (
    <Popover
      {...fade}
      trigger={<View testID="own" style={{ width: 40, height: 40 }} />}
      onOpenChange={({ open }) => user.set(open ? { name: "Dee" } : null)}
    >
      {[user()!.name].map(name => <Text>{`Own ${name}`}</Text>)}
    </Popover>
  );
}

let made = 0;
function Made() {
  made++;
  return <Text>{`Made ${made}`}</Text>;
}

// Nothing its child reads changes: closed and opened again on its way out,
// it keeps the child it has.
function KeptCase() {
  const open = signal(true);
  return (
    <>
      <Button id="kept" onPress={() => open.set(!open())} />
      <Popover {...fade} open={open()} trigger={<View style={{ width: 40, height: 40 }} />}>
        <Made />
      </Popover>
    </>
  );
}

const shown = signal("popover");
mount(() => (
  <ErrorBoundary fallback={(error: Error) => <Text>{`Caught ${error.message}`}</Text>}>
    <View style={{ flex: 1 }}>
      <Button id="show-sheet" onPress={() => shown.set("sheet")} />
      {shown() === "sheet" ? <SheetCase /> : <View><PopoverCase /><OwnCase /><KeptCase /></View>}
    </View>
  </ErrorBoundary>
));
