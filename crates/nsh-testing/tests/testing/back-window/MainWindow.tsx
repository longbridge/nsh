import { mount } from "nsh";
import { Window } from "nsh/desktop";

import { Pages, secondOpen, stack } from "./Pages";

// The app in a window of its own named "main", with a second window that
// has a stack of its own.
const main = stack();
const second = stack();

mount(() => (
  <>
    <Window id="main">
      <Pages name="main" nav={main} />
    </Window>
    <Window id="second" open={secondOpen()} onOpenChange={({ open }) => secondOpen.set(open)}>
      <Pages name="second" nav={second} />
    </Window>
  </>
));
