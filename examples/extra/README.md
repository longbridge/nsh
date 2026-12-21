# Extra

The modules of `nsh-extra`, NSH's official modules that an app installs with `nsh add` rather than every app
carrying them. `nsh.json` lists the crate in `"dependencies"` by path, with the features this example uses, and
`App.tsx` imports them from `nsh-extra`:

```tsx
import { Microphone, Share, Speech } from "nsh-extra";
```

| Feature | What the example shows | Tests |
|---|---|---|
| `microphone` | Raw audio: a capture of 16 kHz mono 16-bit PCM frames, the bytes counted as an app would send them and the last frame's level (`App.tsx`) | `tests/microphone.test.tsx`, with the module's fake microphone recording for the user (`app.fake("nsh-extra/microphone", "record", [samples])`) |
| `share` | The system's share sheet: a link, a file of the app's data directory and a line of text, each pointing the sheet at its button (`App.tsx`) | `tests/share.test.tsx`, with the module's fake share sheet answering for the user (`app.fake("nsh-extra/share", "answer", [{ action, target }])`) |
| `speech` | Dictation: a session with interim transcripts, stopped or aborted (`App.tsx`) | `tests/speech.test.tsx`, with the module's fake recognizer speaking for the user (`app.fake("nsh-extra/speech", "hear", [text])`) |

```sh
nsh run examples/extra
nsh test examples/extra
```
