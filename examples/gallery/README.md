# Gallery

Run `cargo run` from the repository root to explore the native UI demos. The Standard APIs page exercises NSH's file, process, TCP, WebSocket, environment and job APIs. Its utilities card demonstrates the standard library's Buffer, crypto, path, URL and compression integration.

For the TCP and WebSocket echo actions, start the local peers in another terminal:

```sh
python3 examples/gallery/tools/echo.py
```

The helper uses Python's standard library and binds loopback ports 9876 and 9877. Run the gallery on the same machine to reach these peers. File actions use a temporary directory inside the host's configured data directory and remove it afterwards. Process actions use `echo` and `cat` on Unix or `cmd.exe` on Windows; the host checks the executable grants in `nsh.json`.

The web gallery uses the same standard APIs: utilities run in WebAssembly, files persist in the app's private browser filesystem, and both WebSocket interfaces use browser connections. Process and TCP actions display the browser host's typed platform errors.

The **Request host exit** action calls `process.exit(0)` explicitly. Gallery denies this capability in `nsh.json` and displays the expected permission result, keeping the demo open on native hosts and in browsers. The page displays capability and host errors from actions so the same gallery can run under different host policies.

AI Chat is an assistant that builds native UI in its replies. The replies are scripted on every platform and say so; what they build is real. "Build me a focus timer" plans, writes `FocusTimer.tsx` as you watch and runs it beside the conversation, or in the reply where the window is narrow. The follow-ups change the running timer without losing its time, each as a version whose source marks the lines it changed and that can be restored. Conversations keep their messages, reading position and draft, and go on writing while you read another. Type `/` in the composer for the other scenarios. Most answer with something to use: a week of focus time in `nsh/base/plot`, a list of ten thousand rows that counts the cells it keeps, a photo whose parts can be pointed at, an autumn day with a slider for the hour, a riddle with a price to try, two dots that show what goes on while JS is busy, and a search whose quotes link to the pages of nsh.dev. The rest show a reply that loses its connection and a message that waits for one. The data is made up and says so on its card. What a card holds, such as its week or its marks, belongs to its message, so it is as you left it when you scroll or switch back. `demos/chat/scripts.ts` holds the scenarios, `demos/chat/scenes/` their cards and `demos/chat/timerCode.ts` the source shown. `demos/chat/timer.tsx` runs the same timer, with what switches its versions and moves between them added.

On a native desktop the composer's model menu also offers the local Claude and Codex CLIs, which run only once chosen. Install `claude` or `codex` on the host's `PATH` and sign in through it in a terminal first. Each message includes the conversation as context; Stop and leaving the demo end the child process. Codex runs with its read-only sandbox, Claude with its tools disabled, both with their own saved login and configuration. They get the name of an attachment, not the file. Replies have a two-minute deadline, and what goes wrong is told in a sentence with the CLI's own words behind **Details**.
