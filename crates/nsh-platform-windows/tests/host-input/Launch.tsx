// Shows the arguments the app was started with. `Launch.test.tsx` runs it on
// the Windows host.
import { mount, Text } from "nsh";
import { Application, Window } from "nsh/desktop";

mount(() => (
  <Window id="main">
    <Text>{`Arguments ${JSON.stringify(Application.launch().args)}`}</Text>
  </Window>
));
