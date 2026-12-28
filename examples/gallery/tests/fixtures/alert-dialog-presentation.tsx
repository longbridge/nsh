import { mount, platform, signal, Text, View } from "nsh";
import { Window } from "nsh/desktop";
import { AlertDialog, Button } from "nsh/base";

// A regular alert and an action sheet, for the platform to present each in
// its own way (`alert-dialog-presentation.test.tsx`).
function App() {
  const answer = signal("none");
  const ask = async (actionSheet: boolean) => {
    const { action } = await AlertDialog.show({
      title: actionSheet ? "Action sheet" : "Alert",
      description: actionSheet ? "An action sheet of the main window." : "A regular alert.",
      ...(actionSheet ? { presentation: "actionSheet" as const } : {}),
      actions: [
        { label: "Cancel", role: "cancel", id: "cancel" },
        { label: "OK", id: "ok" },
      ],
    });
    answer.set(action ?? "dismissed");
  };
  return (
    <View style={{ flex: 1, padding: 24, gap: 12 }}>
      <Text>{`Platform: ${platform.os}`}</Text>
      <Button onPress={() => void ask(false)}>
        <Text>Show alert</Text>
      </Button>
      <Button onPress={() => void ask(true)}>
        <Text>Show action sheet</Text>
      </Button>
      <Text>{`answer: ${answer()}`}</Text>
    </View>
  );
}

mount(() => <Window id="main">{App}</Window>);
