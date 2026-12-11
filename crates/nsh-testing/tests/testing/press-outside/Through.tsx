import { mount } from "nsh";
import { Window } from "nsh/desktop";

import { Panel } from "./Panel";

// The overlay lets a secondary click outside it go on.
mount(() => <Window id="main">{() => <Panel contextMenuOutside />}</Window>);
